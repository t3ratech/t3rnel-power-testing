//! Minimal MCP client over stdio using newline-delimited JSON-RPC 2.0.

use crate::traits::DriverError;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::process::Stdio;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{oneshot, Mutex};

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

pub struct McpClient {
    child: Mutex<Child>,
    stdin: Mutex<ChildStdin>,
    pending: Arc<Mutex<HashMap<i64, oneshot::Sender<Value>>>>,
    next_id: AtomicI64,
    reader_task: tokio::task::JoinHandle<()>,
}

#[derive(Debug, Clone)]
pub struct McpTool {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

const MAX_MCP_LINE_BYTES: usize = 8 * 1024 * 1024;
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

async fn read_bounded_line(
    reader: &mut BufReader<tokio::process::ChildStdout>,
    buf: &mut Vec<u8>,
    max_bytes: usize,
) -> std::io::Result<Option<String>> {
    buf.clear();
    loop {
        let n = reader.read_until(b'\n', buf).await?;
        if n == 0 {
            if buf.is_empty() {
                return Ok(None);
            }
            break;
        }
        if buf.len() > max_bytes {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "mcp frame exceeds max size",
            ));
        }
        if buf.ends_with(b"\n") {
            break;
        }
    }
    Ok(Some(String::from_utf8_lossy(buf).into_owned()))
}

impl McpClient {
    pub async fn spawn(
        program: &str,
        args: &[&str],
        env: &[(String, String)],
    ) -> Result<Self, McpError> {
        let mut cmd = Command::new(program);
        cmd.args(args)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true);
        for key in CHILD_ENV_ALLOWLIST {
            if let Ok(val) = std::env::var(key) {
                cmd.env(key, val);
            }
        }
        for (k, v) in env {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn().map_err(|e| McpError::Spawn(e.to_string()))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| McpError::Spawn("no stdin".into()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| McpError::Spawn("no stdout".into()))?;

        let pending: Arc<Mutex<HashMap<i64, oneshot::Sender<Value>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let pending_reader = pending.clone();

        let reader_task = tokio::spawn(async move {
            let mut reader = BufReader::new(stdout);
            let mut raw_buf = Vec::with_capacity(4096);
            while let Ok(Some(line)) = read_bounded_line(&mut reader, &mut raw_buf, MAX_MCP_LINE_BYTES).await {
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                let msg: Value = match serde_json::from_str(line) {
                    Ok(v) => v,
                    Err(_) => continue,
                };
                if let Some(id) = msg.get("id").and_then(|v| v.as_i64()) {
                    let mut p = pending_reader.lock().await;
                    if let Some(tx) = p.remove(&id) {
                        let _ = tx.send(msg);
                    }
                }
            }
            // Dropping the senders answers every waiting call with `Closed`.
            pending_reader.lock().await.clear();
        });

        let client = Self {
            child: Mutex::new(child),
            stdin: Mutex::new(stdin),
            pending,
            next_id: AtomicI64::new(1),
            reader_task,
        };

        let _init = client
            .request(
                "initialize",
                json!({
                    "protocolVersion": "2025-03-26",
                    "capabilities": {},
                    "clientInfo": {"name": "t3rnel-power-testing", "version": env!("CARGO_PKG_VERSION")}
                }),
            )
            .await?;
        client.notify("notifications/initialized", json!({})).await?;
        Ok(client)
    }

    async fn write_msg(&self, msg: &Value) -> Result<(), McpError> {
        let mut line =
            serde_json::to_string(msg).map_err(|e| McpError::Protocol(e.to_string()))?;
        line.push('\n');
        let mut stdin = self.stdin.lock().await;
        stdin
            .write_all(line.as_bytes())
            .await
            .map_err(|e| McpError::Transport(e.to_string()))?;
        stdin
            .flush()
            .await
            .map_err(|e| McpError::Transport(e.to_string()))
    }

    async fn request(&self, method: &str, params: Value) -> Result<Value, McpError> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id, tx);
        self.write_msg(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        }))
        .await?;
        let resp = tokio::time::timeout(std::time::Duration::from_secs(120), rx)
            .await
            .map_err(|_| McpError::Timeout)?
            .map_err(|_| McpError::Closed)?;
        if let Some(err) = resp.get("error") {
            return Err(McpError::Rpc {
                code: err.get("code").and_then(|c| c.as_i64()).unwrap_or(-1),
                message: err
                    .get("message")
                    .and_then(|m| m.as_str())
                    .unwrap_or("rpc error")
                    .to_string(),
            });
        }
        Ok(resp.get("result").cloned().unwrap_or(Value::Null))
    }

    async fn notify(&self, method: &str, params: Value) -> Result<(), McpError> {
        self.write_msg(&json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params
        }))
        .await
    }

    pub async fn list_tools(&self) -> Result<Vec<McpTool>, McpError> {
        let res = self.request("tools/list", json!({})).await?;
        let tools = res
            .get("tools")
            .and_then(|t| t.as_array())
            .cloned()
            .unwrap_or_default();
        Ok(tools
            .into_iter()
            .map(|t| McpTool {
                name: t
                    .get("name")
                    .and_then(|n| n.as_str())
                    .unwrap_or("")
                    .to_string(),
                description: t
                    .get("description")
                    .and_then(|d| d.as_str())
                    .unwrap_or("")
                    .to_string(),
                input_schema: t.get("inputSchema").cloned().unwrap_or(json!({})),
            })
            .collect())
    }

    pub async fn call_tool(&self, name: &str, arguments: Value) -> Result<ToolResult, McpError> {
        let res = self
            .request("tools/call", json!({"name": name, "arguments": arguments}))
            .await?;
        Ok(ToolResult::from_value(res))
    }

    pub async fn request_raw(&self, method: &str, params: Value) -> Result<Value, McpError> {
        self.request(method, params).await
    }

    pub async fn shutdown(self) {
        let _ = self.notify("notifications/cancelled", json!({})).await;
        if let Ok(mut c) = self.child.try_lock() {
            let _ = c.kill().await;
        }
        self.reader_task.abort();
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
mod mcp_framing_tests {
    use super::*;

    #[tokio::test]
    async fn a_server_that_ended_is_told_apart_from_a_tool_that_failed() {
        // Answers the start-up, refuses one tool call, and ends on the next.
        let script = r#"read a; echo '{"id":1,"result":{}}'; read b; read c
            echo '{"id":2,"error":{"code":-32000,"message":"no such element"}}'; read d"#;
        let client = McpClient::spawn("sh", &["-c", script], &[]).await.unwrap();
        let call = async || DriverError::from(client.call_tool("click", json!({})).await.unwrap_err());
        let refused = call().await;
        assert!(matches!(refused, DriverError::Tool(_)) && !refused.is_connection_lost(), "{refused}");
        let ended = call().await;
        assert!(matches!(ended, DriverError::Closed) && ended.is_connection_lost(), "{ended}");
        client.child.lock().await.wait().await.unwrap();
        let after = call().await;
        assert!(after.is_connection_lost(), "{after}");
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

    #[tokio::test]
    async fn bounded_frame_cap_handles_valid_and_oversized_lines() {
        let payload = b"{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{}}\n";
        let (mut tx, rx) = tokio::io::duplex(256);
        tx.write_all(payload).await.unwrap();
        drop(tx);

        let mut reader = BufReader::new(rx);
        let mut buf = Vec::new();
        let line = read_bounded_bytes(&mut reader, &mut buf, 1024).await.unwrap();
        assert_eq!(line.as_deref(), Some("{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{}}\n"));

        let oversized = vec![b'a'; 128];
        let (mut tx2, rx2) = tokio::io::duplex(256);
        tx2.write_all(&oversized).await.unwrap();
        drop(tx2);
        let mut reader2 = BufReader::new(rx2);
        let err = read_bounded_bytes(&mut reader2, &mut buf, 64).await.unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    }

    async fn read_bounded_bytes<R: tokio::io::AsyncBufRead + Unpin>(
        reader: &mut R,
        buf: &mut Vec<u8>,
        max_bytes: usize,
    ) -> std::io::Result<Option<String>> {
        buf.clear();
        loop {
            let n = reader.read_until(b'\n', buf).await?;
            if n == 0 {
                if buf.is_empty() {
                    return Ok(None);
                }
                break;
            }
            if buf.len() > max_bytes {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "mcp frame exceeds max size",
                ));
            }
            if buf.ends_with(b"\n") {
                break;
            }
        }
        Ok(Some(String::from_utf8_lossy(buf).into_owned()))
    }
}
