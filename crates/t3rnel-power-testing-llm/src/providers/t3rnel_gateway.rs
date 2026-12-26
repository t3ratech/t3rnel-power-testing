//! T3rnel Gateway LLM provider.

use crate::provider::*;
use async_trait::async_trait;
use serde::Deserialize;
use serde_json::json;
use std::time::Duration;
use t3rnel_power_testing_core::{ModelTier, Usage};

#[derive(Clone)]
pub struct T3rnelGatewayProvider {
    client: reqwest::Client,
    base_url: String,
    token: String,
    project_tag: String,
}

impl std::fmt::Debug for T3rnelGatewayProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("T3rnelGatewayProvider")
            .field("base_url", &self.base_url)
            .field("token", &if self.token.is_empty() { "[EMPTY]" } else { "[REDACTED]" })
            .field("project_tag", &self.project_tag)
            .finish()
    }
}

impl T3rnelGatewayProvider {
    pub fn new(
        base_url: impl Into<String>,
        token: impl Into<String>,
        project_tag: impl Into<String>,
    ) -> Self {
        Self {
            client: reqwest::Client::builder()
                .timeout(Duration::from_secs(600))
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
            base_url: base_url.into().trim_end_matches('/').to_string(),
            token: token.into(),
            project_tag: project_tag.into(),
        }
    }
}

#[derive(Deserialize)]
struct WireResp {
    choices: Vec<Choice>,
    usage: Option<WireUsage>,
    model: Option<String>,
    id: Option<String>,
}

#[derive(Deserialize)]
struct Choice {
    message: Msg,
}

#[derive(Deserialize, Default)]
struct Msg {
    content: Option<serde_json::Value>,
    #[serde(default)]
    tool_calls: Vec<Tc>,
}

#[derive(Deserialize)]
struct Tc {
    id: String,
    function: Fn_,
}

#[derive(Deserialize)]
struct Fn_ {
    name: String,
    arguments: String,
}

#[derive(Deserialize, Default)]
struct WireUsage {
    prompt_tokens: u64,
    completion_tokens: u64,
}

#[async_trait]
impl LlmProvider for T3rnelGatewayProvider {
    fn name(&self) -> &'static str {
        "t3rnel-gateway"
    }

    async fn chat(&self, req: ChatRequest) -> Result<ChatResponse, LlmError> {
        let tools: Vec<serde_json::Value> = req
            .tools
            .iter()
            .map(|t| {
                json!({
                    "type": "function",
                    "function": {"name": t.name, "description": t.description, "parameters": t.parameters}
                })
            })
            .collect();
        let body = json!({
            "model": req.hints.get("model").cloned().unwrap_or_else(|| "auto".into()),
            "messages": req.messages,
            "tools": tools,
            "temperature": req.temperature,
            "max_tokens": req.max_tokens,
            "response_format": if req.json_mode { Some(json!({"type":"json_object"})) } else { None },
            "t3rnel": {
                "project": self.project_tag,
                "tier": format!("{:?}", req.tier).to_lowercase(),
                "role": req.hints.get("role").cloned().unwrap_or_default(),
            }
        });
        let resp = self
            .client
            .post(format!("{}/chat/completions", self.base_url))
            .bearer_auth(&self.token)
            .header("x-t3rnel-project", &self.project_tag)
            .json(&body)
            .send()
            .await
            .map_err(|e| LlmError::Transport(e.to_string()))?;
        let status = resp.status();
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            return Err(LlmError::RateLimited {
                retry_after_ms: 10_000,
            });
        }
        if !status.is_success() {
            let t = resp.text().await.unwrap_or_default();
            let snippet: String = t.chars().take(400).collect();
            return Err(LlmError::Provider(format!(
                "gateway HTTP {}: {}",
                status, snippet
            )));
        }
        let wr: WireResp = resp
            .json()
            .await
            .map_err(|e| LlmError::Transport(e.to_string()))?;
        let choice = wr
            .choices
            .into_iter()
            .next()
            .ok_or_else(|| LlmError::Provider("empty".into()))?;
        let content = match choice.message.content {
            Some(serde_json::Value::String(s)) => MessageContent::text(s),
            Some(serde_json::Value::Array(parts)) => MessageContent::Parts(
                parts
                    .iter()
                    .filter_map(|p| {
                        p.get("text")
                            .and_then(|v| v.as_str())
                            .map(|t| ContentPart::Text {
                                text: t.to_string(),
                            })
                    })
                    .collect(),
            ),
            _ => MessageContent::text(""),
        };
        Ok(ChatResponse {
            message: ChatMessage {
                role: Role::Assistant,
                content,
                tool_calls: choice
                    .message
                    .tool_calls
                    .into_iter()
                    .map(|tc| ToolCall {
                        id: tc.id,
                        name: tc.function.name,
                        arguments: serde_json::from_str(&tc.function.arguments)
                            .unwrap_or(json!({})),
                    })
                    .collect(),
                tool_call_id: None,
                name: None,
            },
            usage: Usage {
                tokens_in: wr.usage.as_ref().map(|u| u.prompt_tokens).unwrap_or(0),
                tokens_out: wr.usage.as_ref().map(|u| u.completion_tokens).unwrap_or(0),
                requests: 1,
                ..Default::default()
            },
            model: wr.model.unwrap_or_else(|| "auto".into()),
            request_id: wr.id,
        })
    }

    async fn resolve_model(&self, _tier: ModelTier) -> Result<String, LlmError> {
        Ok("auto".into())
    }

    async fn health(&self) -> Result<(), LlmError> {
        let resp = self
            .client
            .get(format!("{}/health", self.base_url))
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .map_err(|e| LlmError::Transport(e.to_string()))?;
        if resp.status().is_success() {
            Ok(())
        } else {
            Err(LlmError::Provider("unhealthy".into()))
        }
    }
}
