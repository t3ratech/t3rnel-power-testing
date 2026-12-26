//! t3pt-mcp: the MCP server that AI assistants start. It speaks MCP over stdio through the
//! official Rust SDK and passes every call to the t3pt server's REST API.

use anyhow::Result;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ErrorCode, Implementation,
    ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData, RoleServer, ServerHandler, ServiceExt};
use serde_json::{json, Value};
use t3rnel_power_testing_core::{
    current_name, find_mcp_tool, is_mutating_mcp_tool, mcp_route_for_tool, mcp_tool_specs_json,
    resolve_home_dir, McpProfile,
};

const INSTRUCTIONS: &str = "T3rnel Power Testing runs AI agents that test a product and report bugs. \
Usual order: t3pt_system_check, t3pt_project_create, t3pt_surface_create, optionally t3pt_document_add, \
t3pt_run_launch, then t3pt_run_get, t3pt_finding_list and t3pt_gate_get. IDs are UUIDs that the list \
tools return. Only test systems you own or may test. Start the server with --profile full for \
administration tools.";

struct PowerTesting {
    http: reqwest::Client,
    api: String,
    token: Option<String>,
    read_only: bool,
    tools: Vec<Tool>,
}

impl PowerTesting {
    fn new(api: &str, token: Option<String>, read_only: bool, profile: McpProfile) -> Result<Self> {
        let tools = mcp_tool_specs_json(profile)
            .into_iter()
            .filter(|t| !read_only || t["annotations"]["readOnlyHint"] == true || t["name"] == "t3pt_script_run")
            .map(serde_json::from_value)
            .collect::<Result<_, _>>()?;
        Ok(Self {
            http: reqwest::Client::new(),
            api: api.trim_end_matches('/').to_string(),
            token,
            read_only,
            tools,
        })
    }

    async fn call(&self, name: &str, args: &Value) -> Result<CallToolResult, ErrorData> {
        let script = current_name(name) == "t3pt_script_run";
        if find_mcp_tool(name).is_some() && self.read_only && is_mutating_mcp_tool(name) && !script {
            return Ok(failed(format!(
                "{name} changes data, and this MCP server is read-only (T3PT_MCP_READ_ONLY=1)"
            )));
        }
        let route = mcp_route_for_tool(name, args)
            .map_err(|e| ErrorData::new(ErrorCode(e.code as i32), e.message, None))?;
        let method = reqwest::Method::from_bytes(route.method.as_bytes())
            .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        let mut req = self.http.request(method, format!("{}{}", self.api, route.path));
        if let Some(token) = &self.token {
            req = req.bearer_auth(token);
        }
        if let Some(mut body) = route.body {
            if self.read_only && script {
                body["read_only"] = json!(true);
            }
            req = req.json(&body);
        }
        let answer = async {
            let resp = req.send().await?;
            Ok::<_, reqwest::Error>((resp.status(), resp.text().await?))
        };
        let (status, text) = match answer.await {
            Ok(answer) => answer,
            Err(e) => {
                return Ok(failed(format!(
                    "The t3pt server at {} did not answer ({e}). Start it with t3pt-server, or set T3PT_API to its address.",
                    self.api
                )))
            }
        };
        if !status.is_success() {
            return Ok(failed(format!("HTTP {status}: {text}")));
        }
        let value = match serde_json::from_str::<Value>(&text) {
            Ok(v) if v.is_object() => v,
            Ok(v) => json!({ "value": v }),
            Err(_) => json!({ "text": text }),
        };
        Ok(CallToolResult::structured(value))
    }
}

/// The call failed in a way the assistant can read and react to.
fn failed(message: String) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(message)])
}

impl ServerHandler for PowerTesting {
    fn get_info(&self) -> ServerConfig {
        let mut info = ServerConfig::new(ServerCapabilities::builder().enable_tools().build());
        info.server_info = Implementation::new("t3pt-mcp", env!("CARGO_PKG_VERSION"))
            .with_title("T3rnel Power Testing");
        info.instructions = Some(INSTRUCTIONS.into());
        info
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(self.tools.clone()))
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        self.tools.iter().find(|t| t.name == name).cloned()
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let args = Value::Object(request.arguments.unwrap_or_default());
        Ok(self.call(&request.name, &args).await?.into())
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "warn".into()),
        )
        .with_writer(std::io::stderr)
        .init();

    let api = std::env::var("T3PT_API").unwrap_or_else(|_| "http://127.0.0.1:8080".into());
    let read_only = std::env::var("T3PT_MCP_READ_ONLY")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    let server = PowerTesting::new(&api, resolve_mcp_token(), read_only, resolve_profile_from_args())?;
    server.serve(rmcp::transport::stdio()).await?.waiting().await?;
    Ok(())
}

fn resolve_profile_from_args() -> McpProfile {
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--profile" {
            if let Some(val) = args.next() {
                return McpProfile::parse(&val);
            }
        } else if let Some(val) = arg.strip_prefix("--profile=") {
            return McpProfile::parse(val);
        }
    }
    std::env::var("T3PT_MCP_PROFILE")
        .map(|v| McpProfile::parse(&v))
        .unwrap_or_default()
}

fn resolve_mcp_token() -> Option<String> {
    if let Ok(tok) = std::env::var("T3PT_TOKEN") {
        let t = tok.trim().to_string();
        if !t.is_empty() {
            return Some(t);
        }
    }
    let session_file = resolve_home_dir().join("session.token");
    std::fs::read_to_string(session_file)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rmcp::ClientHandler;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[derive(Clone, Default)]
    struct Assistant;
    impl ClientHandler for Assistant {}

    /// Answers every HTTP request with the same status and body, and keeps what was asked.
    async fn api(status: &'static str, body: &'static str) -> (String, tokio::sync::mpsc::UnboundedReceiver<String>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut buf = vec![0; 16384];
                let n = socket.read(&mut buf).await.unwrap();
                let _ = tx.send(String::from_utf8_lossy(&buf[..n]).into_owned());
                let answer = format!("HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
                socket.write_all(answer.as_bytes()).await.unwrap();
            }
        });
        (address, rx)
    }

    async fn connect(server: PowerTesting) -> rmcp::service::RunningService<rmcp::RoleClient, Assistant> {
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        tokio::spawn(async move { server.serve(theirs).await.unwrap().waiting().await });
        Assistant.serve(ours).await.unwrap()
    }

    fn call(name: &'static str, args: Value) -> CallToolRequestParams {
        CallToolRequestParams::new(name).with_arguments(args.as_object().unwrap().clone())
    }

    #[tokio::test]
    async fn an_mcp_client_lists_the_tools_and_calls_one() {
        let (address, mut asked) = api("200 OK", r#"{"runs":[]}"#).await;
        let client = connect(PowerTesting::new(&address, Some("secret".into()), false, McpProfile::Core).unwrap()).await;
        let tools = client.list_all_tools().await.unwrap();
        assert!(tools.len() <= 22 && tools.iter().any(|t| t.name == "t3pt_run_launch"));
        assert!(tools.iter().all(|t| t.description.is_some() && t.output_schema.is_some() && t.annotations.is_some()));

        let res = client.call_tool(call("t3pt_run_list", json!({"project_id": "p 1"}))).await.unwrap();
        assert_eq!(res.structured_content, Some(json!({"runs": []})));
        let request = asked.recv().await.unwrap();
        assert!(request.starts_with("GET /api/v1/projects/p%201/runs "), "{request}");
        assert!(request.to_lowercase().contains("authorization: bearer secret"));

        // A former name is not listed, and still works.
        client.call_tool(call("t3pt_run_pause", json!({"run_id": "r1"}))).await.unwrap();
        assert!(asked.recv().await.unwrap().starts_with("POST /api/v1/runs/r1/pause "));
        client.cancel().await.unwrap();
    }

    #[tokio::test]
    async fn failures_say_what_happened() {
        let (address, _asked) = api("404 Not Found", r#"{"error":"run not found"}"#).await;
        let client = connect(PowerTesting::new(&address, None, false, McpProfile::Core).unwrap()).await;
        let res = client.call_tool(call("t3pt_run_get", json!({"run_id": "r1"}))).await.unwrap();
        assert_eq!(res.is_error, Some(true));
        assert!(serde_json::to_string(&res).unwrap().contains("run not found"));
        assert!(client.call_tool(call("t3pt_run_get", json!({}))).await.unwrap_err().to_string().contains("run_id"));
        let hostile = client.call_tool(call("t3pt_act", json!({"journey_id": "j", "action_class": "hostile"}))).await;
        assert!(hostile.unwrap_err().to_string().contains("hostile"));

        let nobody = connect(PowerTesting::new("http://127.0.0.1:1", None, false, McpProfile::Core).unwrap()).await;
        let res = nobody.call_tool(call("t3pt_run_list", json!({}))).await.unwrap();
        assert!(serde_json::to_string(&res).unwrap().contains("Start it with t3pt-server"));
    }

    #[tokio::test]
    async fn read_only_lists_and_does_nothing_that_changes_data() {
        let (address, mut asked) = api("200 OK", r#"{"ok":true}"#).await;
        let client = connect(PowerTesting::new(&address, None, true, McpProfile::Full).unwrap()).await;
        let tools = client.list_all_tools().await.unwrap();
        assert!(tools.iter().all(|t| t.name == "t3pt_script_run" || t.annotations.as_ref().unwrap().read_only_hint == Some(true)));
        for name in ["t3pt_run_launch", "t3pt_start_run", "t3pt_run_stop"] {
            let res = client.call_tool(call(name, json!({"project_id": "p", "name": "n"}))).await.unwrap();
            assert_eq!(res.is_error, Some(true), "{name}");
        }
        client.call_tool(call("t3pt_code", json!({"script": "return 1"}))).await.unwrap();
        let first = asked.recv().await.unwrap();
        assert!(first.starts_with("POST /api/v1/codemode/exec ") && first.contains(r#""read_only":true"#), "{first}");
    }
}
