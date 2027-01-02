//! OpenAI-compatible chat-completions provider (OpenAI, Gemini OpenAI endpoint, Groq, OpenRouter, Ollama /v1).

use crate::provider::*;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, HashMap};
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use t3rnel_power_testing_core::{ModelTier, Usage};

#[derive(Clone)]
pub struct OpenAiProvider {
    client: reqwest::Client,
    base_url: String,
    api_key: String,
    models: BTreeMap<String, String>,
    default_model: String,
    /// How long a model in a fallback chain may take before the next one is asked.
    model_patience: Duration,
    last_model_patience: Duration,
}

/// A model that hung or was refused: when it may be asked again, and what it did.
struct Rest {
    until: Instant,
    why: String,
}

/// The resting models by address and name. Every task makes its own provider, so this belongs to
/// the process: a new task does not wait for the same silent model again.
static RESTING: LazyLock<Mutex<HashMap<String, Rest>>> = LazyLock::new(Default::default);

const MODEL_PATIENCE: Duration = Duration::from_secs(45);
/// The same for the last model. Of 9,826 answers to long prompts 97.1% came within 45 s, 98.3%
/// within 90 s and 98.7% within 120 s, so waiting longer than this hardly ever helps.
const LAST_MODEL_PATIENCE: Duration = Duration::from_secs(90);
/// How long a model is passed over that could not be reached or that its provider cannot serve now.
const UNAVAILABLE_REST: Duration = Duration::from_secs(60);
/// How long a model that did not answer is passed over, and the longest any model is.
const MODEL_REST: Duration = Duration::from_secs(300);

impl std::fmt::Debug for OpenAiProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenAiProvider")
            .field("base_url", &self.base_url)
            .field("api_key", &if self.api_key.is_empty() { "[EMPTY]" } else { "[REDACTED]" })
            .field("models", &self.models)
            .field("default_model", &self.default_model)
            .finish()
    }
}

impl OpenAiProvider {
    pub fn new(
        base_url: impl Into<String>,
        api_key: impl Into<String>,
        models: BTreeMap<String, String>,
    ) -> Self {
        Self {
            client: reqwest::Client::builder()
                .timeout(Duration::from_secs(300))
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
            base_url: base_url.into().trim_end_matches('/').to_string(),
            api_key: api_key.into(),
            default_model: models
                .get("reasoning")
                .cloned()
                .unwrap_or_else(|| "gpt-4o".into()),
            models,
            model_patience: MODEL_PATIENCE,
            last_model_patience: LAST_MODEL_PATIENCE,
        }
    }

    fn resting(&self) -> MutexGuard<'static, HashMap<String, Rest>> {
        RESTING.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn rest_key(&self, model: &str) -> String {
        format!("{} {model}", self.base_url)
    }

    /// Pass `model` over for `rest`, so later calls do not pay for the same failure again.
    fn rest_model(&self, model: &str, rest: Duration, why: &str) {
        let until = Instant::now() + rest.min(MODEL_REST);
        self.resting().insert(self.rest_key(model), Rest { until, why: why.into() });
    }

    /// The models of the chain that are not resting.
    fn awake_models(&self, chain: &[String]) -> Vec<String> {
        let now = Instant::now();
        let resting = self.resting();
        chain
            .iter()
            .filter(|m| resting.get(&self.rest_key(m)).is_none_or(|r| r.until <= now))
            .cloned()
            .collect()
    }

    /// Why no model of the chain answers and when the first may be asked again, if one ever may.
    fn nobody_answers(&self, chain: &[String]) -> Option<LlmError> {
        let resting = self.resting();
        let rests: Vec<(&String, &Rest)> =
            chain.iter().filter_map(|m| Some((m, resting.get(&self.rest_key(m))?))).collect();
        let first = rests.iter().map(|(_, r)| r.until).min()?;
        let wait = first.saturating_duration_since(Instant::now()).as_millis() as u64;
        Some(LlmError::NoModelAnswers {
            why: rests.iter().map(|(m, r)| format!("{m} {}", r.why)).collect::<Vec<_>>().join("; "),
            retry_after_ms: wait.max(1_000),
        })
    }

    fn tier_key(t: ModelTier) -> &'static str {
        match t {
            ModelTier::Fast => "fast",
            ModelTier::Reasoning => "reasoning",
            ModelTier::VisionReasoning => "vision_reasoning",
        }
    }
}

#[derive(Serialize)]
struct WireRequest<'a> {
    model: &'a str,
    messages: Vec<serde_json::Value>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tools: Vec<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    response_format: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct WireResponse {
    choices: Vec<WireChoice>,
    usage: Option<WireUsage>,
    model: Option<String>,
    id: Option<String>,
}

#[derive(Deserialize)]
struct WireChoice {
    message: WireMessage,
}

#[derive(Deserialize, Default)]
struct WireMessage {
    content: Option<serde_json::Value>,
    #[serde(default)]
    tool_calls: Vec<WireToolCall>,
}

#[derive(Deserialize)]
struct WireToolCall {
    id: String,
    function: WireFunction,
}

#[derive(Deserialize)]
struct WireFunction {
    name: String,
    arguments: String,
}

#[derive(Deserialize, Default)]
struct WireUsage {
    prompt_tokens: u64,
    completion_tokens: u64,
    #[serde(default)]
    cost: f64,
}

#[async_trait]
impl LlmProvider for OpenAiProvider {
    fn name(&self) -> &'static str {
        "openai-compatible"
    }

    async fn chat(&self, req: ChatRequest) -> Result<ChatResponse, LlmError> {
        let spec = req
            .hints
            .get("model")
            .cloned()
            .unwrap_or_else(|| {
                self.models
                    .get(Self::tier_key(req.tier))
                    .cloned()
                    .unwrap_or_else(|| self.default_model.clone())
            });
        // A tier may name a fallback chain, "a,b,c": a rate-limited or unavailable model hands
        // the call to the next one at once instead of stalling the agent for minutes.
        let chain = model_chain(&spec);
        let mut last_err = None;
        for model in self.awake_models(&chain) {
            // Nobody waits behind the last model, so it may take longer, but not for ever.
            let last = chain.last() == Some(&model);
            let patience = if last { self.last_model_patience } else { self.model_patience };
            let (why, rest) = match tokio::time::timeout(patience, self.chat_with_model(&req, &model)).await {
                Ok(Ok(r)) => {
                    self.resting().remove(&self.rest_key(&model));
                    return Ok(r);
                }
                Err(_) => (format!("did not answer in {} s", patience.as_secs()), MODEL_REST),
                Ok(Err(LlmError::RateLimited { retry_after_ms })) => {
                    ("is rate limited".into(), Duration::from_millis(retry_after_ms))
                }
                Ok(Err(e @ LlmError::Transport(_))) => (e.to_string(), UNAVAILABLE_REST),
                Ok(Err(e @ LlmError::Provider(_))) if is_model_unavailable(&e) => {
                    let why: String = e.to_string().chars().take(160).collect();
                    // A model that does not exist, or that cannot take this one request (too long, an
                    // image it cannot read): not a matter of waiting, and it may take the next call.
                    let not_this_call = is_refusal_of_this_call(&why);
                    last_err = Some(e);
                    if not_this_call {
                        continue;
                    }
                    (why, UNAVAILABLE_REST)
                }
                Ok(Err(e)) => return Err(e),
            };
            tracing::warn!("model {model} {why}; passed over for {rest:?}");
            self.rest_model(&model, rest, &why);
        }
        Err(match (self.nobody_answers(&chain), last_err) {
            (Some(e), _) | (None, Some(e)) => e,
            (None, None) => LlmError::Provider("empty model chain".into()),
        })
    }

    async fn resolve_model(&self, tier: ModelTier) -> Result<String, LlmError> {
        Ok(model_chain(
            &self
                .models
                .get(Self::tier_key(tier))
                .cloned()
                .unwrap_or_else(|| self.default_model.clone()),
        )
        .remove(0))
    }

    async fn health(&self) -> Result<(), LlmError> {
        self.health_check().await
    }
}

/// Split a model spec on commas into a fallback chain; a plain name is a chain of one.
fn model_chain(spec: &str) -> Vec<String> {
    let chain: Vec<String> = spec
        .split(',')
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(String::from)
        .collect();
    if chain.is_empty() {
        vec![spec.to_string()]
    } else {
        chain
    }
}

/// Milliseconds until the `error.retryAtMs` clock time that some gateways put in a 429 body.
fn retry_at_in_body(body: &str) -> Option<u64> {
    let at = serde_json::from_str::<serde_json::Value>(body).ok()?["error"]["retryAtMs"].as_u64()?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_millis() as u64;
    Some(at.saturating_sub(now).max(1_000))
}

/// Whether the model refused this call itself, which waiting cannot change.
fn is_refusal_of_this_call(why: &str) -> bool {
    ["HTTP 404", "HTTP 413", "HTTP 422", "routed providers rejected"].iter().any(|k| why.contains(k))
}

/// A provider error that means "this model cannot serve the call", so the next model may.
fn is_model_unavailable(e: &LlmError) -> bool {
    let LlmError::Provider(msg) = e else {
        return false;
    };
    let m = msg.to_ascii_lowercase();
    m.contains("http 404")
        || m.contains("not available")
        || m.contains("exhausted")
        || m.contains("tool-calling")
        || m.contains("no_tools_model")
        // a free tier's daily allowance is spent; reported as HTTP 400
        || m.contains("neuron budget")
        // Gateway-side upstream failures: another model may be served by a healthy upstream.
        || m.contains("http 502")
        || m.contains("http 503")
        || m.contains("http 504")
        // This model cannot take this request (too long, an image it cannot read, or a provider
        // that refuses it); another model in the chain may.
        || m.contains("http 413")
        || m.contains("http 422")
        || m.contains("routed providers rejected")
}

impl OpenAiProvider {
    async fn chat_with_model(&self, req: &ChatRequest, model: &str) -> Result<ChatResponse, LlmError> {
        let model = model.to_string();
        let tools: Vec<serde_json::Value> = req
            .tools
            .iter()
            .map(|t| {
                json!({
                    "type": "function",
                    "function": {
                        "name": t.name,
                        "description": t.description,
                        "parameters": t.parameters,
                    }
                })
            })
            .collect();

        let wire = WireRequest {
            model: &model,
            messages: req.messages.iter().map(ChatMessage::to_openai_wire).collect(),
            tools,
            temperature: req.temperature,
            max_tokens: req.max_tokens,
            response_format: if req.json_mode {
                Some(json!({"type": "json_object"}))
            } else {
                None
            },
        };

        let mut builder = self
            .client
            .post(format!("{}/chat/completions", self.base_url))
            .json(&wire);
        if !self.api_key.is_empty() {
            builder = builder.bearer_auth(&self.api_key);
        }

        let resp = builder
            .send()
            .await
            .map_err(|e| LlmError::Transport(e.to_string()))?;

        let status = resp.status();
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            let header = resp
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse::<u64>().ok())
                .map(|secs| secs.saturating_mul(1000));
            let retry_after_ms = match header {
                Some(ms) => ms,
                None => retry_at_in_body(&resp.text().await.unwrap_or_default()).unwrap_or(5_000),
            };
            return Err(LlmError::RateLimited { retry_after_ms });
        }
        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            return Err(LlmError::Auth(format!("HTTP {}", status)));
        }
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            let snippet: String = body.chars().take(500).collect();
            return Err(LlmError::Provider(format!("HTTP {}: {}", status, snippet)));
        }

        let wr: WireResponse = resp
            .json()
            .await
            .map_err(|e| LlmError::Transport(e.to_string()))?;
        let choice = wr
            .choices
            .into_iter()
            .next()
            .ok_or_else(|| LlmError::Provider("no choices".into()))?;

        let content = match choice.message.content {
            Some(serde_json::Value::String(s)) => MessageContent::text(s),
            Some(serde_json::Value::Array(parts)) => {
                let mut out = Vec::new();
                for p in parts {
                    if let Some(t) = p.get("text").and_then(|v| v.as_str()) {
                        out.push(ContentPart::Text {
                            text: t.to_string(),
                        });
                    }
                }
                MessageContent::Parts(out)
            }
            _ => MessageContent::text(""),
        };

        let tool_calls: Vec<ToolCall> = choice
            .message
            .tool_calls
            .into_iter()
            .map(|tc| ToolCall {
                id: tc.id,
                name: tc.function.name,
                arguments: serde_json::from_str(&tc.function.arguments).unwrap_or(json!({})),
            })
            .collect();

        let usage = Usage {
            tokens_in: wr.usage.as_ref().map(|u| u.prompt_tokens).unwrap_or(0),
            tokens_out: wr.usage.as_ref().map(|u| u.completion_tokens).unwrap_or(0),
            requests: 1,
            cost_usd: wr.usage.as_ref().map(|u| u.cost).unwrap_or(0.0),
            ..Default::default()
        };

        Ok(ChatResponse {
            message: ChatMessage {
                role: Role::Assistant,
                content,
                tool_calls,
                tool_call_id: None,
                name: None,
            },
            usage,
            model: wr.model.unwrap_or(model),
            request_id: wr.id,
        })
    }

    async fn health_check(&self) -> Result<(), LlmError> {
        let mut req = self
            .client
            .get(format!("{}/models", self.base_url))
            .timeout(Duration::from_secs(10));
        if !self.api_key.is_empty() {
            req = req.bearer_auth(&self.api_key);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| LlmError::Transport(e.to_string()))?;
        if resp.status().is_success() {
            Ok(())
        } else {
            Err(LlmError::Provider(format!("health HTTP {}", resp.status())))
        }
    }
}

#[cfg(test)]
mod chain_tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn model_specs_split_into_fallback_chains() {
        assert_eq!(model_chain("auto"), vec!["auto"]);
        assert_eq!(model_chain(" a , b,,c "), vec!["a", "b", "c"]);
        assert!(is_model_unavailable(&LlmError::Provider("HTTP 404 Not Found: Model 'x' is not available".into())));
        assert!(is_model_unavailable(&LlmError::Provider("HTTP 429: All models exhausted".into())));
        assert!(!is_model_unavailable(&LlmError::Provider("HTTP 400: bad request".into())));
        assert!(is_model_unavailable(&LlmError::Provider(
            "HTTP 502 Bad Gateway: All 3 routed attempt(s) failed with upstream provider errors".into()
        )));
        assert!(is_model_unavailable(&LlmError::Provider(
            "HTTP 422: none of your available models support tools. no_tools_model".into()
        )));
        assert!(is_model_unavailable(&LlmError::Provider(
            "HTTP 400: Cloudflare neuron budget: this call may use up to 667 neurons".into()
        )));
        assert!(is_model_unavailable(&LlmError::Provider(
            "HTTP 422 Unprocessable Entity: This request includes an image, but none of your available models support vision".into()
        )));
        assert!(is_model_unavailable(&LlmError::Provider(
            "HTTP 400 Bad Request: All routed providers rejected the request as invalid".into()
        )));
        assert!(is_model_unavailable(&LlmError::Provider("HTTP 413 Payload Too Large: too long".into())));
        assert!(!is_model_unavailable(&LlmError::Auth("HTTP 401".into())));
    }

    /// A gateway where "hangs" never answers in time, "limited" is rate limited and the rest work.
    /// Returns its base URL and the models it was asked for, in order.
    async fn fake_gateway() -> (String, Arc<Mutex<Vec<String>>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        let asked = Arc::new(Mutex::new(Vec::new()));
        let log = asked.clone();
        tokio::spawn(async move {
            loop {
                let (mut sock, _) = listener.accept().await.unwrap();
                let log = log.clone();
                tokio::spawn(async move {
                    let mut seen = String::new();
                    let mut buf = [0u8; 4096];
                    while !seen.contains("messages") {
                        let n = sock.read(&mut buf).await.unwrap();
                        seen.push_str(&String::from_utf8_lossy(&buf[..n]));
                    }
                    let model = ["hangs", "limited", "works", "narrow"]
                        .into_iter()
                        .find(|m| seen.contains(&format!("\"{m}\"")))
                        .unwrap();
                    log.lock().unwrap().push(model.to_string());
                    if model == "hangs" {
                        tokio::time::sleep(Duration::from_secs(30)).await;
                    }
                    let (status, body) = if model == "narrow" {
                        ("413 Payload Too Large", r#"{"error":{"message":"too large"}}"#.to_string())
                    } else if model == "limited" {
                        let at = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() + 60_000;
                        ("429 Too Many Requests", format!(r#"{{"error":{{"message":"paused","retryAtMs":{at}}}}}"#))
                    } else {
                        ("200 OK", r#"{"model":"works","choices":[{"message":{"role":"assistant","content":"hi"},"finish_reason":"stop"}]}"#.to_string())
                    };
                    let _ = sock
                        .write_all(format!("HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).as_bytes())
                        .await;
                });
            }
        });
        (base, asked)
    }

    fn provider_for(base: &str, chain: &str) -> OpenAiProvider {
        let mut provider = OpenAiProvider::new(base, "k", BTreeMap::from([("fast".to_string(), chain.to_string())]));
        provider.model_patience = Duration::from_millis(200);
        provider.last_model_patience = Duration::from_millis(300);
        provider
    }

    fn fast_request() -> ChatRequest {
        ChatRequest {
            messages: vec![],
            tools: vec![],
            tier: ModelTier::Fast,
            json_mode: false,
            temperature: None,
            max_tokens: None,
            hints: BTreeMap::new(),
        }
    }

    /// A model that hangs or is rate limited hands the call on, and later calls do not ask it again.
    #[tokio::test]
    async fn a_model_that_failed_is_passed_over_and_then_rested() {
        let (base, asked) = fake_gateway().await;
        let started = Instant::now();
        for _ in 0..2 {
            // Each task makes its own provider; what the last one learned still holds.
            let reply = provider_for(&base, "hangs,limited,works").chat(fast_request()).await;
            assert!(reply.is_ok(), "{reply:?}");
        }
        assert!(started.elapsed() < Duration::from_secs(10));
        assert_eq!(*asked.lock().unwrap(), ["hangs", "limited", "works", "works"]);
    }

    /// The last model gets a limit too, and with every model resting nobody is asked before the
    /// first one is due back.
    #[tokio::test]
    async fn when_no_model_answers_the_caller_learns_why_and_how_long() {
        let (base, asked) = fake_gateway().await;
        let provider = provider_for(&base, "limited,hangs");
        let started = Instant::now();
        for _ in 0..2 {
            match provider.chat(fast_request()).await {
                Err(LlmError::NoModelAnswers { why, retry_after_ms }) => {
                    assert!((50_000..=60_000).contains(&retry_after_ms), "{retry_after_ms}");
                    assert!(why.contains("limited is rate limited; hangs did not answer"), "{why}");
                }
                other => panic!("{other:?}"),
            }
        }
        assert!(started.elapsed() < Duration::from_secs(10));
        assert_eq!(*asked.lock().unwrap(), ["limited", "hangs"]);
    }

    /// A model too small for one request hands it on and is asked again for the next one.
    #[tokio::test]
    async fn a_model_that_refuses_one_call_is_not_rested() {
        let (base, asked) = fake_gateway().await;
        for _ in 0..2 {
            let reply = provider_for(&base, "narrow,works").chat(fast_request()).await;
            assert!(reply.is_ok(), "{reply:?}");
        }
        assert_eq!(*asked.lock().unwrap(), ["narrow", "works", "narrow", "works"]);
        match provider_for(&base, "narrow").chat(fast_request()).await {
            Err(LlmError::Provider(why)) => assert!(why.contains("HTTP 413"), "{why}"),
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn a_service_that_is_down_is_waited_for() {
        let gone = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap();
        let reply = provider_for(&format!("http://{gone}/v1"), "a").chat(fast_request()).await;
        assert!(matches!(reply, Err(LlmError::NoModelAnswers { .. })), "{reply:?}");
    }

    #[test]
    fn a_rested_model_is_asked_again_once_its_rest_ends() {
        let provider = provider_for("http://x", "a,b");
        let chain = || model_chain("a,b");
        provider.rest_model("a", Duration::from_secs(60), "hung");
        assert_eq!(provider.awake_models(&chain()), ["b"]);
        provider.rest_model("a", Duration::ZERO, "hung");
        assert_eq!(provider.awake_models(&chain()), ["a", "b"]);
    }
}
