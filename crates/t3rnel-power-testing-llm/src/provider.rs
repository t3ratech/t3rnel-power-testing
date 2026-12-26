//! Core `LlmProvider` trait and typed chat request/response structures.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use t3rnel_power_testing_core::{ModelTier, Usage};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: Role,
    pub content: MessageContent,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    System,
    User,
    Assistant,
    Tool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum MessageContent {
    Text(String),
    Parts(Vec<ContentPart>),
}

impl MessageContent {
    pub fn text(s: impl Into<String>) -> Self {
        Self::Text(s.into())
    }
    pub fn as_text(&self) -> String {
        match self {
            MessageContent::Text(s) => s.clone(),
            MessageContent::Parts(parts) => parts
                .iter()
                .filter_map(|p| match p {
                    ContentPart::Text { text, .. } => Some(text.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentPart {
    Text { text: String },
    ImageUrl { image_url: ImageUrl },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageUrl {
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl ChatMessage {
    pub fn system(s: impl Into<String>) -> Self {
        Self {
            role: Role::System,
            content: MessageContent::text(s),
            tool_calls: vec![],
            tool_call_id: None,
            name: None,
        }
    }
    pub fn user(s: impl Into<String>) -> Self {
        Self {
            role: Role::User,
            content: MessageContent::text(s),
            tool_calls: vec![],
            tool_call_id: None,
            name: None,
        }
    }
    pub fn assistant_text(s: impl Into<String>) -> Self {
        Self {
            role: Role::Assistant,
            content: MessageContent::text(s),
            tool_calls: vec![],
            tool_call_id: None,
            name: None,
        }
    }
    pub fn tool_result(
        id: impl Into<String>,
        name: impl Into<String>,
        content: impl Into<String>,
    ) -> Self {
        Self {
            role: Role::Tool,
            content: MessageContent::text(content),
            tool_calls: vec![],
            tool_call_id: Some(id.into()),
            name: Some(name.into()),
        }
    }

    /// The OpenAI chat-completions wire form of this message.
    ///
    /// Tool calls must be `{id, type: "function", function: {name, arguments}}` with
    /// `arguments` a JSON **string**; the internal `ToolCall` shape is rejected by strict
    /// OpenAI-compatible servers ("messages.N: Invalid input").
    pub fn to_openai_wire(&self) -> serde_json::Value {
        let mut m = serde_json::Map::new();
        m.insert(
            "role".into(),
            serde_json::to_value(self.role).unwrap_or(serde_json::Value::Null),
        );
        m.insert(
            "content".into(),
            serde_json::to_value(&self.content).unwrap_or(serde_json::Value::Null),
        );
        if !self.tool_calls.is_empty() {
            let calls: Vec<serde_json::Value> = self
                .tool_calls
                .iter()
                .map(|tc| {
                    let arguments = match &tc.arguments {
                        serde_json::Value::String(s) => s.clone(),
                        other => other.to_string(),
                    };
                    serde_json::json!({
                        "id": tc.id,
                        "type": "function",
                        "function": { "name": tc.name, "arguments": arguments },
                    })
                })
                .collect();
            m.insert("tool_calls".into(), serde_json::Value::Array(calls));
        }
        if let Some(id) = &self.tool_call_id {
            m.insert("tool_call_id".into(), serde_json::json!(id));
        }
        if let Some(name) = &self.name {
            m.insert("name".into(), serde_json::json!(name));
        }
        serde_json::Value::Object(m)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub parameters: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: serde_json::Value,
}

#[derive(Debug, Clone)]
pub struct ChatRequest {
    pub messages: Vec<ChatMessage>,
    pub tools: Vec<ToolSpec>,
    pub tier: ModelTier,
    pub json_mode: bool,
    pub temperature: Option<f32>,
    pub max_tokens: Option<u32>,
    pub hints: BTreeMap<String, String>,
}

#[derive(Debug, Clone)]
pub struct ChatResponse {
    pub message: ChatMessage,
    pub usage: Usage,
    pub model: String,
    pub request_id: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum LlmError {
    #[error("provider error: {0}")]
    Provider(String),
    #[error("rate limited, retry after {retry_after_ms}ms")]
    RateLimited { retry_after_ms: u64 },
    #[error("auth failed: {0}")]
    Auth(String),
    #[error("context too large")]
    ContextOverflow,
    #[error("cancelled")]
    Cancelled,
    #[error("transport: {0}")]
    Transport(String),
    /// Every model that could take the call is resting or refused it. Waiting is all that helps.
    #[error("no model answers: {why}")]
    NoModelAnswers { why: String, retry_after_ms: u64 },
}

impl LlmError {
    pub fn is_retryable(&self) -> bool {
        matches!(self, LlmError::RateLimited { .. } | LlmError::Transport(_))
    }
}

/// Bounded retry for transient provider errors.
#[derive(Debug, Clone, Copy)]
pub struct RetryPolicy {
    /// Total attempts including the first.
    pub max_attempts: u32,
    /// Longest single wait. A server asking for longer is waited for this long, then retried.
    pub max_wait_ms: u64,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 4,
            max_wait_ms: 90_000,
        }
    }
}

/// Call `provider.chat`, retrying rate limits (after the server's `retry_after`, capped) and
/// transport errors (exponential backoff from one second). Other errors return at once.
pub async fn chat_with_retry(
    provider: &dyn LlmProvider,
    req: ChatRequest,
    policy: RetryPolicy,
) -> Result<ChatResponse, LlmError> {
    let mut attempt = 0u32;
    loop {
        attempt += 1;
        match provider.chat(req.clone()).await {
            Ok(resp) => return Ok(resp),
            Err(e) if e.is_retryable() && attempt < policy.max_attempts => {
                let wait_ms = match &e {
                    LlmError::RateLimited { retry_after_ms } => *retry_after_ms,
                    _ => 1_000u64 << (attempt - 1).min(5),
                }
                .min(policy.max_wait_ms);
                tracing::warn!(
                    "llm call failed ({e}); retry {attempt}/{} in {wait_ms}ms",
                    policy.max_attempts - 1
                );
                tokio::time::sleep(std::time::Duration::from_millis(wait_ms)).await;
            }
            Err(e) => return Err(e),
        }
    }
}

#[async_trait]
pub trait LlmProvider: Send + Sync {
    fn name(&self) -> &'static str;

    async fn chat(&self, req: ChatRequest) -> Result<ChatResponse, LlmError>;

    async fn chat_stream(&self, req: ChatRequest) -> Result<ChatStream, LlmError> {
        let resp = self.chat(req).await?;
        let text = resp.message.content.as_text();
        Ok(Box::pin(futures::stream::once(async move {
            Ok::<StreamChunk, LlmError>(StreamChunk {
                delta: text,
                done: true,
                usage: Some(resp.usage),
                tool_calls: resp.message.tool_calls,
            })
        })))
    }

    async fn resolve_model(&self, tier: ModelTier) -> Result<String, LlmError>;

    async fn health(&self) -> Result<(), LlmError>;
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StreamChunk {
    pub delta: String,
    pub done: bool,
    pub usage: Option<Usage>,
    #[serde(default)]
    pub tool_calls: Vec<ToolCall>,
}

pub type ChatStream =
    std::pin::Pin<Box<dyn futures::Stream<Item = Result<StreamChunk, LlmError>> + Send>>;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn assistant_with_call(arguments: serde_json::Value) -> ChatMessage {
        ChatMessage {
            role: Role::Assistant,
            content: MessageContent::text(""),
            tool_calls: vec![ToolCall {
                id: "c1".into(),
                name: "snap".into(),
                arguments,
            }],
            tool_call_id: None,
            name: None,
        }
    }

    #[test]
    fn assistant_tool_calls_use_the_openai_wire_shape() {
        let w = assistant_with_call(json!({"a": 1})).to_openai_wire();
        assert_eq!(w["role"], "assistant");
        let tc = &w["tool_calls"][0];
        assert_eq!(tc["id"], "c1");
        assert_eq!(tc["type"], "function");
        assert!(tc.get("name").is_none(), "name must live under `function`");
        assert!(tc.get("arguments").is_none());
        assert_eq!(tc["function"]["name"], "snap");
        assert_eq!(tc["function"]["arguments"], "{\"a\":1}");
    }

    #[test]
    fn string_arguments_are_passed_through_unchanged() {
        let w = assistant_with_call(json!("{\"already\":true}")).to_openai_wire();
        assert_eq!(w["tool_calls"][0]["function"]["arguments"], "{\"already\":true}");
    }

    #[test]
    fn tool_results_carry_their_call_id_and_plain_messages_have_no_tool_calls() {
        let r = ChatMessage::tool_result("c1", "snap", "done").to_openai_wire();
        assert_eq!(r["role"], "tool");
        assert_eq!(r["tool_call_id"], "c1");
        assert_eq!(r["name"], "snap");
        assert_eq!(r["content"], "done");
        let u = ChatMessage::user("hi").to_openai_wire();
        assert_eq!(u["role"], "user");
        assert!(u.get("tool_calls").is_none());
        assert!(u.get("tool_call_id").is_none());
    }

    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Arc;

    struct Flaky {
        fail_with: fn(u32) -> Option<LlmError>,
        calls: Arc<AtomicU32>,
    }

    #[async_trait]
    impl LlmProvider for Flaky {
        fn name(&self) -> &'static str {
            "flaky"
        }
        async fn resolve_model(&self, _tier: ModelTier) -> Result<String, LlmError> {
            Ok("m".into())
        }
        async fn health(&self) -> Result<(), LlmError> {
            Ok(())
        }
        async fn chat(&self, _req: ChatRequest) -> Result<ChatResponse, LlmError> {
            let n = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
            match (self.fail_with)(n) {
                Some(e) => Err(e),
                None => Ok(ChatResponse {
                    message: ChatMessage::assistant_text("ok"),
                    usage: Usage::default(),
                    model: "m".into(),
                    request_id: None,
                }),
            }
        }
    }

    fn request() -> ChatRequest {
        ChatRequest {
            messages: vec![ChatMessage::user("hi")],
            tools: vec![],
            tier: ModelTier::Fast,
            json_mode: false,
            temperature: None,
            max_tokens: None,
            hints: BTreeMap::new(),
        }
    }

    const FAST: RetryPolicy = RetryPolicy {
        max_attempts: 3,
        max_wait_ms: 5,
    };

    async fn run(fail_with: fn(u32) -> Option<LlmError>) -> (Result<ChatResponse, LlmError>, u32) {
        let calls = Arc::new(AtomicU32::new(0));
        let p = Flaky {
            fail_with,
            calls: calls.clone(),
        };
        let r = chat_with_retry(&p, request(), FAST).await;
        (r, calls.load(Ordering::SeqCst))
    }

    #[tokio::test]
    async fn a_rate_limit_is_retried_until_it_clears() {
        let (r, calls) = run(|n| (n < 3).then_some(LlmError::RateLimited { retry_after_ms: 1 })).await;
        assert!(r.is_ok());
        assert_eq!(calls, 3);
    }

    #[tokio::test]
    async fn auth_errors_are_not_retried() {
        let (r, calls) = run(|_| Some(LlmError::Auth("no".into()))).await;
        assert!(matches!(r, Err(LlmError::Auth(_))));
        assert_eq!(calls, 1);
    }

    #[tokio::test]
    async fn it_gives_up_after_the_attempt_limit_and_returns_the_last_error() {
        let (r, calls) = run(|_| Some(LlmError::RateLimited { retry_after_ms: 1 })).await;
        assert!(matches!(r, Err(LlmError::RateLimited { .. })));
        assert_eq!(calls, 3);
    }
}
