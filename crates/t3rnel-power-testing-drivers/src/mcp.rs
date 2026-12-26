//! MCP client over stdio for the browser and device drivers, on the official Rust SDK.

use crate::traits::DriverError;
use rmcp::model::{CallToolRequestParams, ClientCapabilities, ClientConfig, Implementation};
use rmcp::service::{RunningService, ServiceError};
use rmcp::transport::TokioChildProcess;
use rmcp::{RoleClient, ServiceExt};
use serde_json::Value;
use std::future::Future;
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;

#[derive(Debug, thiserror::Error)]
pub enum McpError {
    #[error("spawn failed: {0}")]
    Spawn(String),
    #[error("rpc error {code}: {message}")]
    Rpc { code: i64, message: String },
    #[error("timeout")]
    Timeout,
    #[error("server closed")]
    Closed,
    #[error("protocol: {0}")]
    Protocol(String),
    #[error("transport: {0}")]
    Transport(String),
}

/// A tool that answered with an error is told apart from a server that is no longer there.
impl From<McpError> for DriverError {
    fn from(e: McpError) -> Self {
        match e {
            McpError::Rpc { .. } | McpError::Protocol(_) => Self::Tool(e.to_string()),
            McpError::Timeout => Self::Timeout("the browser tool to answer".into()),
            McpError::Closed => Self::Closed,
            McpError::Spawn(why) => Self::Unavailable(why),
            McpError::Transport(why) => Self::Transport(why),
        }
    }
}

impl From<ServiceError> for McpError {
    fn from(e: ServiceError) -> Self {
        match e {
            ServiceError::McpError(e) => Self::Rpc { code: e.code.0.into(), message: e.message.into_owned() },
            ServiceError::TransportClosed | ServiceError::Cancelled { .. } => Self::Closed,
            ServiceError::TransportSend(e) => Self::Transport(e.to_string()),
            ServiceError::Timeout { .. } => Self::Timeout,
            other => Self::Protocol(other.to_string()),
        }
    }
}

const ANSWER_WITHIN: Duration = Duration::from_secs(120);

pub struct McpClient {
    service: RunningService<RoleClient, ClientConfig>,
}

#[derive(Debug, Clone)]
pub struct McpTool {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

const CHILD_ENV_ALLOWLIST: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "LANG",
    "LC_ALL",
    "TERM",
    "TMPDIR",
    "TEMP",
    "TMP",
    "XDG_RUNTIME_DIR",
    "XDG_CONFIG_HOME",
    "XDG_CACHE_HOME",
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "DBUS_SESSION_BUS_ADDRESS",
    "ANDROID_HOME",
    "ANDROID_SDK_ROOT",
];

async fn in_time<T, E>(work: impl Future<Output = Result<T, E>>) -> Result<Result<T, E>, McpError> {
    tokio::time::timeout(ANSWER_WITHIN, work).await.map_err(|_| McpError::Timeout)
}

impl McpClient {
    pub async fn spawn(
        program: &str,
        args: &[&str],
        env: &[(String, String)],
    ) -> Result<Self, McpError> {
        let mut cmd = Command::new(program);
        cmd.args(args).env_clear();
        for key in CHILD_ENV_ALLOWLIST {
            if let Ok(val) = std::env::var(key) {
                cmd.env(key, val);
            }
        }
        cmd.envs(env.iter().map(|(k, v)| (k, v)));
        let (transport, _) = TokioChildProcess::builder(cmd)
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| McpError::Spawn(e.to_string()))?;
        let config = ClientConfig::new(
            ClientCapabilities::default(),
            Implementation::new("t3rnel-power-testing", env!("CARGO_PKG_VERSION")),
        );
        let service = in_time(config.serve(transport))
            .await?
            .map_err(|e| McpError::Protocol(e.to_string()))?;
        Ok(Self { service })
    }

    pub async fn list_tools(&self) -> Result<Vec<McpTool>, McpError> {
        Ok(in_time(self.service.list_all_tools())
            .await??
            .into_iter()
            .map(|t| McpTool {
                name: t.name.into_owned(),
                description: t.description.unwrap_or_default().into_owned(),
                input_schema: Value::Object((*t.input_schema).clone()),
            })
            .collect())
    }

    pub async fn call_tool(&self, name: &str, arguments: Value) -> Result<ToolResult, McpError> {
        let mut call = CallToolRequestParams::new(name.to_string());
        if let Value::Object(map) = arguments {
            call = call.with_arguments(map);
        }
        // The answer to a call in flight is dropped when the server ends; that is a lost server.
        let answer = in_time(self.service.call_tool(call)).await?;
        if answer.is_err() && self.service.is_transport_closed() {
            return Err(McpError::Closed);
        }
        let raw = serde_json::to_value(answer?).map_err(|e| McpError::Protocol(e.to_string()))?;
        Ok(ToolResult::from_value(raw))
    }

    /// Ends the server together with the processes it started.
    pub async fn shutdown(self) {
        if let Err(e) = self.service.cancel().await {
            tracing::warn!("an MCP server did not end cleanly: {e}");
        }
    }
}

#[derive(Debug, Clone)]
pub struct ToolResult {
    pub text: String,
    pub is_error: bool,
    pub raw: Value,
}

impl ToolResult {
    fn from_value(v: Value) -> Self {
        let is_error = v.get("isError").and_then(|b| b.as_bool()).unwrap_or(false);
        let mut text = String::new();
        if let Some(content) = v.get("content").and_then(|c| c.as_array()) {
            for block in content {
                if block.get("type").and_then(|t| t.as_str()) == Some("text") {
                    if let Some(t) = block.get("text").and_then(|t| t.as_str()) {
                        if !text.is_empty() {
                            text.push('\n');
                        }
                        text.push_str(t);
                    }
                }
            }
        }
        if text.is_empty() {
            if let Some(s) = v.as_str() {
                text = s.to_string();
            }
        }
        Self {
            text,
            is_error,
            raw: v,
        }
    }

    pub fn json(&self) -> Option<Value> {
        let t = self.text.trim();
        if t.starts_with('{') || t.starts_with('[') {
            serde_json::from_str(t).ok()
        } else {
            None
        }
    }

    pub fn require_ok(&self) -> Result<(), McpError> {
        if self.is_error {
            Err(McpError::Rpc {
                code: -32000,
                message: self.text.clone(),
            })
        } else {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn a_server_that_ended_is_told_apart_from_a_tool_that_failed() {
        // Answers the start-up, refuses one tool call, and ends on the next. $1 is each request's id.
        let script = r#"id() { sed -E 's/.*"id":([0-9]+).*/\1/'; }
            read -r a; echo "{\"jsonrpc\":\"2.0\",\"id\":$(echo "$a" | id),\"result\":{\"protocolVersion\":\"2025-03-26\",\"capabilities\":{\"tools\":{}},\"serverInfo\":{\"name\":\"s\",\"version\":\"1\"}}}"
            read -r b; read -r c
            echo "{\"jsonrpc\":\"2.0\",\"id\":$(echo "$c" | id),\"error\":{\"code\":-32000,\"message\":\"no such element\"}}"; read -r d"#;
        let client = McpClient::spawn("sh", &["-c", script], &[]).await.unwrap();
        let call = async || DriverError::from(client.call_tool("click", json!({})).await.unwrap_err());
        let refused = call().await;
        assert!(matches!(refused, DriverError::Tool(_)) && !refused.is_connection_lost(), "{refused}");
        assert!(refused.to_string().contains("no such element"));
        let ended = call().await;
        assert!(ended.is_connection_lost(), "{ended}");
        let after = call().await;
        assert!(after.is_connection_lost(), "{after}");
    }

    #[tokio::test]
    async fn a_program_that_is_missing_or_no_mcp_server_is_reported() {
        assert!(matches!(McpClient::spawn("t3pt-no-such-program", &[], &[]).await, Err(McpError::Spawn(_))));
        assert!(matches!(McpClient::spawn("true", &[], &[]).await, Err(McpError::Protocol(_))));
    }

    #[test]
    fn tool_result_parses_text_error_and_json_blocks() {
        let ok = ToolResult::from_value(json!({
            "isError": false,
            "content": [
                { "type": "image", "data": "ignored" },
                { "type": "text", "text": "{\"url\":\"http://127.0.0.1:3000\"}" }
            ]
        }));
        assert!(!ok.is_error);
        assert!(ok.require_ok().is_ok());
        assert_eq!(
            ok.json().unwrap()["url"].as_str(),
            Some("http://127.0.0.1:3000")
        );

        let err = ToolResult::from_value(json!({
            "isError": true,
            "content": [{ "type": "text", "text": "element not found" }]
        }));
        assert!(err.is_error);
        assert!(err.require_ok().is_err());
        assert!(err.json().is_none());
    }
}
