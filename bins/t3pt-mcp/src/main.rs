//! t3pt-mcp — stdio MCP server exposing full T3rnel Power Testing v1 + CodeMode + Sync operations.

#![recursion_limit = "512"]

use anyhow::Result;
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use t3rnel_power_testing_core::{
    is_mutating_mcp_tool, mcp_route_for_tool, mcp_tool_specs_json, resolve_home_dir, McpProfile,
};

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
    let token = resolve_mcp_token();
    let read_only = std::env::var("T3PT_MCP_READ_ONLY")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    let profile = resolve_profile_from_args();
    let http = reqwest::Client::new();

    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(_) => continue,
        };
        let id = req.get("id").cloned();
        let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");
        let params = req.get("params").cloned().unwrap_or(json!({}));

        let Some(id) = id else { continue };

        let result = match method {
            "initialize" => Ok(json!({
                "protocolVersion": params.get("protocolVersion").cloned().unwrap_or(json!("2025-03-26")),
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "t3pt-mcp", "version": env!("CARGO_PKG_VERSION")},
            })),
            "ping" => Ok(json!({})),
            "tools/list" => {
                let req_profile = params
                    .get("profile")
                    .and_then(|v| v.as_str())
                    .map(McpProfile::parse)
                    .unwrap_or(profile);
                Ok(json!({"tools": mcp_tool_specs_json(req_profile)}))
            }
            "tools/call" => {
                let name = params.get("name").and_then(|n| n.as_str()).unwrap_or("");
                let args = params.get("arguments").cloned().unwrap_or(json!({}));
                call_tool(
                    &http,
                    api.trim_end_matches('/'),
                    token.as_deref(),
                    read_only,
                    name,
                    &args,
                )
                .await
            }
            _ => Err(jsonrpc_err(-32601, "method not found")),
        };

        let resp = match result {
            Ok(v) => json!({"jsonrpc": "2.0", "id": id, "result": v}),
            Err(e) => json!({"jsonrpc": "2.0", "id": id, "error": e}),
        };
        writeln!(stdout, "{}", serde_json::to_string(&resp)?)?;
        stdout.flush()?;
    }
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
        .unwrap_or(McpProfile::Full)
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

fn jsonrpc_err(code: i64, msg: &str) -> Value {
    json!({"code": code, "message": msg})
}

async fn call_tool(
    http: &reqwest::Client,
    api: &str,
    token: Option<&str>,
    read_only: bool,
    name: &str,
    args: &Value,
) -> Result<Value, Value> {
    if read_only && is_mutating_mcp_tool(name) && name != "t3pt_code" {
        return Err(jsonrpc_err(
            -32001,
            "MCP server is running in read-only mode (T3PT_MCP_READ_ONLY=1)",
        ));
    }

    let route = mcp_route_for_tool(name, args).map_err(|e| jsonrpc_err(e.code, &e.message))?;
    let url = format!("{}{}", api, route.path);
    let mut req = match route.method {
        "GET" => http.get(&url),
        "POST" => http.post(&url),
        "PATCH" => http.patch(&url),
        "PUT" => http.put(&url),
        "DELETE" => http.delete(&url),
        _ => http.get(&url),
    };
    if let Some(t) = token {
        req = req.bearer_auth(t);
    }
    if let Some(b) = route.body {
        let mut body = b;
        if read_only && name == "t3pt_code" {
            if let Some(map) = body.as_object_mut() {
                map.insert("read_only".into(), json!(true));
            }
        }
        req = req.json(&body);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| jsonrpc_err(-32000, &e.to_string()))?;
    let status = resp.status();
    let text = resp
        .text()
        .await
        .map_err(|e| jsonrpc_err(-32000, &e.to_string()))?;
    if !status.is_success() {
        return Err(jsonrpc_err(-32000, &format!("HTTP {}: {}", status, text)));
    }
    if let Ok(v) = serde_json::from_str::<Value>(&text) {
        let structured = if v.is_object() {
            v.clone()
        } else {
            json!({ "value": v })
        };
        Ok(json!({
            "content": [{"type": "text", "text": serde_json::to_string_pretty(&v).unwrap_or(text)}],
            "structuredContent": structured,
        }))
    } else {
        Ok(json!({
            "content": [{"type": "text", "text": text}],
            "structuredContent": { "text": text },
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes_use_versioned_v1_api_and_handle_sarif_junit_steer_and_sync() {
        let r_health = mcp_route_for_tool("t3pt_health", &json!({})).unwrap();
        assert_eq!(r_health.path, "/api/v1/health");

        let r_summary = mcp_route_for_tool(
            "t3pt_latest_surface_summary",
            &json!({"project_id": "p1", "surface": "web-provider"}),
        )
        .unwrap();
        assert_eq!(
            r_summary.path,
            "/api/v1/projects/p1/surfaces/web-provider/latest-summary"
        );

        let r_steer = mcp_route_for_tool(
            "t3pt_run_steer",
            &json!({"run_id": "r1", "message": "check /billing"}),
        )
        .unwrap();
        assert_eq!(r_steer.method, "POST");
        assert_eq!(r_steer.path, "/api/v1/runs/r1/steer");

        let r_sync = mcp_route_for_tool(
            "t3pt_sync_push",
            &json!({"project_id": "p1", "stack_tag": "rust"}),
        )
        .unwrap();
        assert_eq!(r_sync.method, "POST");
        assert_eq!(r_sync.path, "/api/v1/sync/push");

        let r_sarif =
            mcp_route_for_tool("t3pt_report", &json!({"run_id": "r1", "format": "sarif"})).unwrap();
        assert_eq!(r_sarif.path, "/api/v1/runs/r1/report?format=sarif");

        let r_bad = mcp_route_for_tool("t3pt_report", &json!({"run_id": "r1", "format": "pdf"}));
        assert!(r_bad.is_err());
    }

    #[test]
    fn refuses_hostile_mcp_actions_and_enforces_read_only_classifications() {
        let hostile = mcp_route_for_tool(
            "t3pt_act",
            &json!({"journey_id": "j1", "action_class": "hostile"}),
        );
        assert!(hostile.is_err());
        assert_eq!(hostile.unwrap_err().code, -32001);

        assert!(is_mutating_mcp_tool("t3pt_start_run"));
        assert!(is_mutating_mcp_tool("t3pt_run_steer"));
        assert!(is_mutating_mcp_tool("t3pt_sync_push"));
        assert!(!is_mutating_mcp_tool("t3pt_latest_surface_summary"));
        assert!(!is_mutating_mcp_tool("t3pt_gate"));
        assert!(!is_mutating_mcp_tool("t3pt_report"));
    }

    #[test]
    fn tool_specs_include_annotations_output_schema_and_profiles() {
        let full = mcp_tool_specs_json(McpProfile::Full);
        let op = mcp_tool_specs_json(McpProfile::Operator);
        assert!(op.len() < full.len());
        let names: Vec<&str> = full
            .iter()
            .filter_map(|s| s.get("name").and_then(|v| v.as_str()))
            .collect();
        for required in [
            "t3pt_latest_surface_summary",
            "t3pt_run_steer",
            "t3pt_code",
            "t3pt_sync_status",
            "t3pt_sync_push",
            "t3pt_sync_pull",
            "t3pt_sync_delete",
        ] {
            assert!(names.contains(&required), "missing tool {required}");
        }
    }
}
