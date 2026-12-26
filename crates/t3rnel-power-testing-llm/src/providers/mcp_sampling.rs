//! MCP `sampling/createMessage` LLM provider for host-delegated inference.

use crate::provider::*;
use async_trait::async_trait;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;
use t3rnel_power_testing_core::{ModelTier, Usage};

#[async_trait]
pub trait SamplingTransport: Send + Sync {
    async fn create_message(&self, params: Value) -> Result<Value, LlmError>;
    async fn health(&self) -> Result<(), LlmError>;
}

#[derive(Clone)]
pub struct HttpMcpSamplingTransport {
    client: reqwest::Client,
    endpoint: String,
    bearer_token: Option<String>,
}

impl HttpMcpSamplingTransport {
    pub fn new(endpoint: impl Into<String>, bearer_token: Option<String>) -> Self {
        let ep = endpoint.into();
        let normalized = ep
            .strip_prefix("mcp+")
            .unwrap_or(&ep)
            .trim_end_matches('/')
            .to_string();
        Self {
            client: reqwest::Client::builder()
                .timeout(Duration::from_secs(180))
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
            endpoint: normalized,
            bearer_token,
        }
    }
}

#[async_trait]
impl SamplingTransport for HttpMcpSamplingTransport {
    async fn create_message(&self, params: Value) -> Result<Value, LlmError> {
        let rpc = json!({
            "jsonrpc": "2.0",
            "id": uuid::Uuid::now_v7().to_string(),
            "method": "sampling/createMessage",
            "params": params,
        });
        let mut req = self.client.post(&self.endpoint).json(&rpc);
        if let Some(tok) = &self.bearer_token {
            if !tok.is_empty() {
                req = req.bearer_auth(tok);
            }
        }
        let resp = req
            .send()
            .await
            .map_err(|e| LlmError::Transport(e.to_string()))?;
        let status = resp.status();
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            return Err(LlmError::RateLimited {
                retry_after_ms: 5_000,
            });
        }
        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            return Err(LlmError::Auth(format!("MCP sampling HTTP {status}")));
        }
        if !status.is_success() {
            let txt = resp.text().await.unwrap_or_default();
            return Err(LlmError::Provider(format!(
                "MCP sampling HTTP {status}: {}",
                txt.chars().take(400).collect::<String>()
            )));
        }
        let envelope: Value = resp
            .json()
            .await
            .map_err(|e| LlmError::Transport(e.to_string()))?;
        if let Some(err) = envelope.get("error") {
            let msg = err
                .get("message")
                .and_then(|v| v.as_str())
                .unwrap_or("sampling error");
            return Err(LlmError::Provider(msg.to_string()));
        }
        Ok(envelope.get("result").cloned().unwrap_or(envelope))
    }

    async fn health(&self) -> Result<(), LlmError> {
        let parsed = reqwest::Url::parse(&self.endpoint)
            .map_err(|e| LlmError::Provider(format!("invalid MCP sampling endpoint: {e}")))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(LlmError::Provider(
                "MCP sampling endpoint must use http or https".into(),
            ));
        }
        Ok(())
    }
}

pub struct McpSamplingProvider {
    transport: Arc<dyn SamplingTransport>,
    models: BTreeMap<String, String>,
}

impl std::fmt::Debug for McpSamplingProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpSamplingProvider")
            .field("models", &self.models)
            .finish()
    }
}

impl McpSamplingProvider {
    pub fn with_transport(
        transport: Arc<dyn SamplingTransport>,
        models: BTreeMap<String, String>,
    ) -> Self {
        Self { transport, models }
    }

    pub fn from_http(
        endpoint: impl Into<String>,
        bearer_token: Option<String>,
        models: BTreeMap<String, String>,
    ) -> Self {
        Self::with_transport(
            Arc::new(HttpMcpSamplingTransport::new(endpoint, bearer_token)),
            models,
        )
    }

    fn tier_key(tier: ModelTier) -> &'static str {
        match tier {
            ModelTier::Fast => "fast",
            ModelTier::Reasoning => "reasoning",
            ModelTier::VisionReasoning => "vision_reasoning",
        }
    }

    pub fn build_sampling_params(&self, req: &ChatRequest) -> Value {
        let mut system_parts = Vec::new();
        let mut messages = Vec::new();
        for msg in &req.messages {
            let text = msg.content.as_text();
            match msg.role {
                Role::System => {
                    if !text.trim().is_empty() {
                        system_parts.push(text);
                    }
                }
                Role::User | Role::Tool => {
                    messages.push(json!({
                        "role": "user",
                        "content": { "type": "text", "text": text }
                    }));
                }
                Role::Assistant => {
                    messages.push(json!({
                        "role": "assistant",
                        "content": { "type": "text", "text": text }
                    }));
                }
            }
        }
        if !req.tools.is_empty() {
            let tool_names: Vec<&str> = req.tools.iter().map(|t| t.name.as_str()).collect();
            system_parts.push(format!("Available tools: {}", tool_names.join(", ")));
        }
        let hint_model = req
            .hints
            .get("model")
            .cloned()
            .or_else(|| self.models.get(Self::tier_key(req.tier)).cloned());
        let (speed_priority, intelligence_priority) = match req.tier {
            ModelTier::Fast => (0.9, 0.3),
            ModelTier::Reasoning => (0.3, 0.9),
            ModelTier::VisionReasoning => (0.2, 1.0),
        };
        let mut hints = Vec::new();
        if let Some(m) = hint_model {
            hints.push(json!({ "name": m }));
        }
        json!({
            "messages": messages,
            "systemPrompt": system_parts.join("\n\n"),
            "maxTokens": req.max_tokens.unwrap_or(2048),
            "temperature": req.temperature,
            "modelPreferences": {
                "hints": hints,
                "speedPriority": speed_priority,
                "intelligencePriority": intelligence_priority,
            }
        })
    }

    pub fn parse_sampling_result(result: &Value) -> Result<ChatResponse, LlmError> {
        let text = match result.get("content") {
            Some(Value::Object(obj)) => obj
                .get("text")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            Some(Value::String(s)) => s.clone(),
            Some(Value::Array(arr)) => arr
                .iter()
                .filter_map(|p| p.get("text").and_then(|v| v.as_str()))
                .collect::<Vec<_>>()
                .join("\n"),
            _ => {
                return Err(LlmError::Provider(
                    "MCP sampling result missing content".into(),
                ));
            }
        };
        let model = result
            .get("model")
            .and_then(|v| v.as_str())
            .unwrap_or("mcp-host")
            .to_string();
        let usage = result
            .get("usage")
            .map(|u| Usage {
                tokens_in: u.get("inputTokens").and_then(|x| x.as_u64()).unwrap_or(0),
                tokens_out: u.get("outputTokens").and_then(|x| x.as_u64()).unwrap_or(0),
                requests: 1,
                ..Default::default()
            })
            .unwrap_or(Usage {
                requests: 1,
                ..Default::default()
            });
        Ok(ChatResponse {
            message: ChatMessage::assistant_text(text),
            usage,
            model,
            request_id: None,
        })
    }
}

#[async_trait]
impl LlmProvider for McpSamplingProvider {
    fn name(&self) -> &'static str {
        "mcp-sampling"
    }

    async fn chat(&self, req: ChatRequest) -> Result<ChatResponse, LlmError> {
        let params = self.build_sampling_params(&req);
        let result = self.transport.create_message(params).await?;
        Self::parse_sampling_result(&result)
    }

    async fn resolve_model(&self, tier: ModelTier) -> Result<String, LlmError> {
        Ok(self
            .models
            .get(Self::tier_key(tier))
            .cloned()
            .unwrap_or_else(|| "mcp-host".into()))
    }

    async fn health(&self) -> Result<(), LlmError> {
        self.transport.health().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::Mutex;

    struct FakeTransport {
        seen: Mutex<Vec<Value>>,
        reply: Value,
    }

    #[async_trait]
    impl SamplingTransport for FakeTransport {
        async fn create_message(&self, params: Value) -> Result<Value, LlmError> {
            self.seen.lock().await.push(params);
            Ok(self.reply.clone())
        }
        async fn health(&self) -> Result<(), LlmError> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn formats_sampling_request_and_parses_host_reply() {
        let transport = Arc::new(FakeTransport {
            seen: Mutex::new(vec![]),
            reply: json!({
                "role": "assistant",
                "model": "host-reasoning-model",
                "content": { "type": "text", "text": "{\"ok\":true}" },
                "stopReason": "endTurn",
                "usage": { "inputTokens": 42, "outputTokens": 11 }
            }),
        });
        let provider = McpSamplingProvider::with_transport(
            transport.clone(),
            BTreeMap::from([("reasoning".into(), "host-reasoning".into())]),
        );

        let resp = provider
            .chat(ChatRequest {
                messages: vec![
                    ChatMessage::system("Follow the workspace contract."),
                    ChatMessage::user("Verify health endpoint."),
                ],
                tools: vec![],
                tier: ModelTier::Reasoning,
                json_mode: true,
                temperature: Some(0.1),
                max_tokens: Some(512),
                hints: BTreeMap::new(),
            })
            .await
            .expect("sampling chat");

        assert_eq!(resp.message.content.as_text(), "{\"ok\":true}");
        assert_eq!(resp.model, "host-reasoning-model");
        assert_eq!(resp.usage.tokens_in, 42);
        assert_eq!(resp.usage.tokens_out, 11);

        let sent = transport.seen.lock().await;
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["systemPrompt"], "Follow the workspace contract.");
        assert_eq!(sent[0]["messages"][0]["role"], "user");
        assert_eq!(
            sent[0]["modelPreferences"]["hints"][0]["name"],
            "host-reasoning"
        );
    }
}
