//! Hosted StreamableHTTP MCP server endpoint (`POST /mcp` and `POST /api/v1/mcp`)
//! with Role RBAC enforcement and ToolGateway policy/secret/SSRF mediation.

use crate::auth::Role;
use crate::mcp_dispatch::dispatch_v1;
use crate::state::ApiState;
use axum::{
    extract::{Extension, Query, State},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::Arc;
use t3rnel_power_testing_core::{
    current_name, find_mcp_tool, mcp_catalog, mcp_route_for_tool, mcp_tool_specs_json, ActionClass, AgentRole,
    EnvironmentTag, McpProfile, RunId,
};
use t3rnel_power_testing_gateway::{
    ActionRequest, CompiledPolicy, Gateway, GatewayPolicy, LockedSecretBroker,
};
use utoipa::ToSchema;

#[derive(Deserialize, Default)]
pub struct McpHttpQuery {
    #[serde(default)]
    pub profile: Option<String>,
}

#[derive(Deserialize, ToSchema)]
pub struct McpJsonRpcRequest {
    #[serde(default = "default_rpc_ver")]
    pub jsonrpc: String,
    #[serde(default)]
    pub id: Option<Value>,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

fn default_rpc_ver() -> String {
    "2.0".into()
}

fn rpc_ok(id: Value, result: Value) -> Json<Value> {
    Json(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

fn rpc_err(id: Value, code: i64, msg: &str) -> Json<Value> {
    Json(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": msg } }))
}

#[utoipa::path(
    post,
    path = "/api/v1/mcp",
    tag = "mcp",
    params(("profile" = Option<String>, Query, description = "core (default) or full")),
    request_body = McpJsonRpcRequest,
    responses((status = 200, description = "MCP JSON-RPC 2.0 response"))
)]
pub async fn mcp_http(
    State(s): State<ApiState>,
    opt_role: Option<Extension<Role>>,
    Query(q): Query<McpHttpQuery>,
    Json(req): Json<McpJsonRpcRequest>,
) -> Json<Value> {
    let role = opt_role.map(|e| e.0).unwrap_or(Role::Viewer);
    let id = req.id.clone().unwrap_or(Value::Null);
    let default_profile = q
        .profile
        .as_deref()
        .map(McpProfile::parse)
        .unwrap_or_default();

    let res = match req.method.as_str() {
        "initialize" => Ok(json!({
            "protocolVersion": req.params.get("protocolVersion").cloned().unwrap_or(json!("2025-03-26")),
            "capabilities": { "tools": {} },
            "serverInfo": {
                "name": "t3pt-mcp-http",
                "version": env!("CARGO_PKG_VERSION"),
            }
        })),
        "ping" => Ok(json!({})),
        "tools/list" => {
            let profile = req
                .params
                .get("profile")
                .and_then(Value::as_str)
                .map(McpProfile::parse)
                .unwrap_or(default_profile);
            Ok(json!({ "tools": mcp_tool_specs_json(profile) }))
        }
        "tools/call" => {
            let name = req.params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = req
                .params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            execute_hosted_mcp_tool(&s, role, name, &args).await
        }
        _ => Err((-32601, "method not found".to_string())),
    };

    match res {
        Ok(v) => rpc_ok(id, v),
        Err((code, msg)) => rpc_err(id, code, &msg),
    }
}

async fn execute_hosted_mcp_tool(
    s: &ApiState,
    role: Role,
    name: &str,
    args: &Value,
) -> Result<Value, (i64, String)> {
    let Some(spec) = find_mcp_tool(name) else {
        return Err((-32602, format!("unknown tool '{name}'")));
    };

    if !spec.read_only && !role.can_mutate() && spec.name != "t3pt_script_run" {
        return Err((
            -32001,
            format!("viewer token cannot invoke mutating MCP tool '{name}'"),
        ));
    }

    let target = opened_address(spec.name, args).unwrap_or_else(|| "internal".to_string());
    let gw = build_mcp_gateway(s, &target).await;
    let cfg = s.config.read().await.clone();
    let env = if cfg.local_only {
        EnvironmentTag::Local
    } else {
        EnvironmentTag::Staging
    };
    let class = if spec.read_only {
        ActionClass::Read
    } else {
        ActionClass::WriteSafe
    };
    let scan_params = scrub_expected_secret_inputs(spec.name, args);
    let action = ActionRequest {
        agent: AgentRole::Conductor,
        agent_instance: None,
        run_id: extract_run_id(args).unwrap_or_default(),
        context_id: None,
        surface: None,
        env,
        class,
        tool: spec.name.to_string(),
        target: target.clone(),
        params: scan_params,
        secret_refs: vec![],
        attestation: None,
    };

    let decision = gw.check(&action).await;
    if !decision.allow && !decision.needs_approval {
        return Err((
            -32001,
            decision
                .reason
                .unwrap_or_else(|| "denied by MCP tool gateway".into()),
        ));
    }

    tracing::info!(
        tool = name,
        role = ?role,
        target = %target,
        "hosted mcp tool authorized via gateway"
    );

    let route = mcp_route_for_tool(name, args).map_err(|e| (e.code, e.message))?;
    let mut body = route.body;
    if !role.can_mutate() && spec.name == "t3pt_script_run" {
        if let Some(ref mut v) = body {
            if let Some(map) = v.as_object_mut() {
                map.insert("read_only".into(), json!(true));
            }
        }
    }

    let out = dispatch_v1(s, role, route.method, &route.path, body)
        .await
        .map_err(|e| {
            let code = if e.1 == axum::http::StatusCode::FORBIDDEN {
                -32001
            } else if e.1 == axum::http::StatusCode::BAD_REQUEST {
                -32602
            } else {
                -32000
            };
            (code, e.0.to_string())
        })?;

    let redacted = gw.redact(&out, &[]).await;
    let structured = if redacted.is_object() {
        redacted.clone()
    } else {
        json!({ "value": redacted })
    };
    let text = serde_json::to_string_pretty(&structured).unwrap_or_else(|_| "{}".into());
    Ok(json!({
        "content": [{ "type": "text", "text": text }],
        "structuredContent": structured,
    }))
}

/// `target` is the address this call opens, or "internal". Only that one address is in scope.
async fn build_mcp_gateway(s: &ApiState, target: &str) -> Gateway {
    let mut role_tools = BTreeMap::new();
    let names: Vec<String> = mcp_catalog().into_iter().map(|t| t.name.to_string()).collect();
    role_tools.insert(AgentRole::Conductor.as_str().to_string(), names);
    let policy = GatewayPolicy {
        scope_allow: if target == "internal" { vec![] } else { vec![target.to_string()] },
        scope_deny: vec![],
        role_tools,
        role_rate_per_min: BTreeMap::from([(AgentRole::Conductor.as_str().to_string(), 1200)]),
        run_max_requests: 0,
        production_allow: vec![],
        approval_required: vec![],
        block_private_ips_on_non_local: !s.config.read().await.local_only,
    };
    Gateway::new(CompiledPolicy::compile(policy), Arc::new(LockedSecretBroker))
}

/// The address the tool itself opens. Other tools only store the addresses they are given, and a
/// run checks each one against the project's scope before an agent opens it.
fn opened_address(tool: &str, args: &Value) -> Option<String> {
    if tool != "t3pt_scope_verify" {
        return None;
    }
    let url = args.get("target_url")?.as_str()?.trim();
    (url.starts_with("http://") || url.starts_with("https://")).then(|| url.to_string())
}

fn extract_run_id(args: &Value) -> Option<RunId> {
    args.get("run_id")
        .and_then(Value::as_str)
        .and_then(|r| RunId::parse(r).ok())
}

fn scrub_expected_secret_inputs(tool: &str, args: &Value) -> Value {
    if !matches!(current_name(tool), "t3pt_vault_set" | "t3pt_scope_verify") {
        return args.clone();
    }
    let mut cloned = args.clone();
    if let Some(map) = cloned.as_object_mut() {
        for field in ["secret", "expected_token"] {
            if map.contains_key(field) {
                map.insert(field.into(), json!("[INPUT_SCRUBBED]"));
            }
        }
    }
    cloned
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use std::time::Duration;
    use t3rnel_power_testing_bus::Bus;
    use t3rnel_power_testing_core::{InboxId, ProjectId};
    use t3rnel_power_testing_host::ports::{InboxError, InboxQuestion, OperatorInbox};
    use t3rnel_power_testing_store::Store;

    struct DummyInbox;
    #[async_trait]
    impl OperatorInbox for DummyInbox {
        async fn ask(&self, q: InboxQuestion) -> Result<InboxId, InboxError> {
            Ok(q.id)
        }
        async fn wait_answer(
            &self,
            _id: InboxId,
            _timeout: Duration,
        ) -> Result<Option<String>, InboxError> {
            Ok(None)
        }
        async fn open(&self) -> Result<Vec<InboxQuestion>, InboxError> {
            Ok(vec![])
        }
    }

    fn test_state() -> ApiState {
        let store = Store::connect_lazy("postgres://127.0.0.1:5432/t3pt").unwrap();
        let bus = Bus::new(store.clone());
        ApiState::new(store, bus, Arc::new(DummyInbox), None)
    }

    #[tokio::test]
    async fn viewer_cannot_call_mutating_mcp_tool_and_list_respects_profile() {
        let state = test_state();
        let list = mcp_http(
            State(state.clone()),
            Some(Extension(Role::Viewer)),
            Query(McpHttpQuery {
                profile: Some("operator".into()),
            }),
            Json(McpJsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(json!(1)),
                method: "tools/list".into(),
                params: json!({}),
            }),
        )
        .await;
        let tools = list.0["result"]["tools"].as_array().unwrap();
        assert!(!tools.is_empty());
        assert!(tools
            .iter()
            .any(|t| t["name"] == "t3pt_run_launch"));

        let denied = mcp_http(
            State(state),
            Some(Extension(Role::Viewer)),
            Query(McpHttpQuery::default()),
            Json(McpJsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(json!(2)),
                method: "tools/call".into(),
                params: json!({
                    "name": "t3pt_project_create",
                    "arguments": { "name": "blocked" }
                }),
            }),
        )
        .await;
        assert_eq!(denied.0["error"]["code"], -32001);
        let _ = ProjectId::new();
    }
}
