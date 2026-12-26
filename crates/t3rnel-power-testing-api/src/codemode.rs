//! Sandboxed CodeMode REST endpoints (`/api/v1/codemode/exec` and `/api/v1/codemode/sdk`)
//! exposing typed `t3pt.*` SDK methods over authenticated RBAC dispatch.

use crate::auth::Role;
use crate::codemode_eval::{execute_script, SdkCaller, MAX_DEPTH, MAX_LOOP_ITERS, MAX_SCRIPT_BYTES, MAX_SDK_CALLS, MAX_STEPS};
use crate::mcp_dispatch::dispatch_v1;
use crate::state::{ApiError, ApiState};
use axum::{
    extract::{Extension, State},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use t3rnel_power_testing_core::{current_name, is_mutating_mcp_tool, mcp_route_for_tool};
use utoipa::ToSchema;

#[derive(Deserialize, ToSchema)]
pub struct ExecCodeModeBody {
    pub script: String,
    #[serde(default)]
    pub params: Value,
    #[serde(default)]
    pub read_only: bool,
}

#[utoipa::path(
    get,
    path = "/api/v1/codemode/sdk",
    tag = "codemode",
    responses((status = 200, description = "Typed t3pt.* CodeMode SDK documentation and sandbox limits"))
)]
pub async fn get_codemode_sdk() -> Json<Value> {
    Json(json!({
        "namespace": "t3pt",
        "limits": {
            "max_script_bytes": MAX_SCRIPT_BYTES,
            "max_steps": MAX_STEPS,
            "max_sdk_calls": MAX_SDK_CALLS,
            "max_loop_iters": MAX_LOOP_ITERS,
            "max_depth": MAX_DEPTH,
        },
        "methods": [
            {"name": "health", "args": {}, "mutates": false},
            {"name": "probes", "args": {}, "mutates": false},
            {"name": "projects", "args": {}, "mutates": false},
            {"name": "project", "args": {"project_id": "string"}, "mutates": false},
            {"name": "createProject", "args": {"name": "string", "description": "string"}, "mutates": true},
            {"name": "surfaces", "args": {"project_id": "string"}, "mutates": false},
            {"name": "latestSurfaceSummary", "args": {"project_id": "string", "surface": "string"}, "mutates": false},
            {"name": "ratings", "args": {"project_id": "string", "run_id": "string?"}, "mutates": false},
            {"name": "runs", "args": {"project_id": "string"}, "mutates": false},
            {"name": "recentRuns", "args": {}, "mutates": false},
            {"name": "startRun", "args": {"project_id": "string", "name": "string", "max_cycles": "int?"}, "mutates": true},
            {"name": "steerRun", "args": {"run_id": "string", "message": "string", "role": "string?", "surface_id": "string?"}, "mutates": true},
            {"name": "pauseRun", "args": {"run_id": "string"}, "mutates": true},
            {"name": "resumeRun", "args": {"run_id": "string"}, "mutates": true},
            {"name": "stopRun", "args": {"run_id": "string"}, "mutates": true},
            {"name": "findings", "args": {"project_id": "string", "status": "string?", "surface_id": "string?", "run_id": "string?", "severity": "string?"}, "mutates": false},
            {"name": "updateFinding", "args": {"id": "string", "status": "string?", "severity": "string?"}, "mutates": true},
            {"name": "waiveFinding", "args": {"id": "string", "reason": "string"}, "mutates": true},
            {"name": "claims", "args": {"project_id": "string", "verdict": "string?", "surface_id": "string?"}, "mutates": false},
            {"name": "observations", "args": {"run_id": "string", "surface_id": "string?", "limit": "int?"}, "mutates": false},
            {"name": "gate", "args": {"run_id": "string"}, "mutates": false},
            {"name": "report", "args": {"run_id": "string", "format": "json|md|html|sarif|junit"}, "mutates": false},
            {"name": "syncStatus", "args": {"project_id": "string?"}, "mutates": false},
            {"name": "syncPush", "args": {"project_id": "string", "cloud_project_id": "string?", "stack_tag": "string?"}, "mutates": true},
            {"name": "syncPull", "args": {"project_id": "string", "cloud_project_id": "string?", "stack_tag": "string?"}, "mutates": true},
        ],
        "note": "Every t3pt_<tool> name from the full MCP catalog is also callable via t3pt.<tool_name>(args)."
    }))
}

#[utoipa::path(
    post,
    path = "/api/v1/codemode/exec",
    tag = "codemode",
    request_body = ExecCodeModeBody,
    responses((status = 200, description = "Script execution result"), (status = 400, description = "Script error or limit exceeded"), (status = 403, description = "Viewer token attempted mutating SDK call"))
)]
pub async fn exec_codemode(
    State(s): State<ApiState>,
    opt_role: Option<Extension<Role>>,
    Json(b): Json<ExecCodeModeBody>,
) -> Result<Json<Value>, ApiError> {
    let role = opt_role.map(|e| e.0).unwrap_or(Role::Viewer);
    exec_codemode_with_role(&s, role, b).await
}

pub async fn exec_codemode_with_role(
    s: &ApiState,
    role: Role,
    b: ExecCodeModeBody,
) -> Result<Json<Value>, ApiError> {
    let effective_role = if b.read_only { Role::Viewer } else { role };
    let caller = ApiSdkCaller {
        state: s.clone(),
        role: effective_role,
    };
    let params = if b.params.is_null() { json!({}) } else { b.params };
    match execute_script(&b.script, params, &caller).await {
        Ok((result, steps, sdk_calls)) => Ok(Json(json!({
            "ok": true,
            "result": result,
            "steps": steps,
            "sdk_calls": sdk_calls,
        }))),
        Err(msg) => {
            if msg.contains("forbidden:") {
                Err(ApiError::forbidden(msg))
            } else {
                Err(ApiError::bad(msg))
            }
        }
    }
}

struct ApiSdkCaller {
    state: ApiState,
    role: Role,
}

#[async_trait::async_trait]
impl SdkCaller for ApiSdkCaller {
    async fn call(&self, method: &str, args: Value) -> Result<Value, String> {
        let tool_name = resolve_sdk_tool(method);
        if current_name(tool_name) == "t3pt_script_run" {
            return Err("a script cannot start another script".into());
        }
        if is_mutating_mcp_tool(tool_name) && !self.role.can_mutate() {
            return Err(format!(
                "forbidden: viewer role cannot execute mutating SDK helper '{method}'"
            ));
        }
        let route = mcp_route_for_tool(tool_name, &args).map_err(|e| e.message)?;
        dispatch_v1(&self.state, self.role, route.method, &route.path, route.body)
            .await
            .map_err(|e| {
                if e.1 == axum::http::StatusCode::FORBIDDEN {
                    format!("forbidden: {}", e.0)
                } else {
                    e.0.to_string()
                }
            })
    }
}

fn resolve_sdk_tool(method: &str) -> &str {
    match method {
        "health" => "t3pt_health",
        "version" => "t3pt_version",
        "probes" => "t3pt_probes",
        "doctor" => "t3pt_doctor",
        "projects" => "t3pt_projects",
        "project" | "getProject" => "t3pt_project_get",
        "createProject" => "t3pt_project_create",
        "updateProject" => "t3pt_project_update",
        "pinBaseline" => "t3pt_project_pin_baseline",
        "ratings" => "t3pt_ratings",
        "surfaces" => "t3pt_surfaces",
        "createSurface" => "t3pt_surface_create",
        "updateSurface" => "t3pt_surface_update",
        "latestSurfaceSummary" | "latest_surface_summary" => "t3pt_latest_surface_summary",
        "personas" => "t3pt_personas",
        "journeys" => "t3pt_journeys",
        "runJourney" => "t3pt_act",
        "schedules" => "t3pt_schedules",
        "createSchedule" => "t3pt_schedule_create",
        "toggleSchedule" => "t3pt_schedule_toggle",
        "deleteSchedule" => "t3pt_schedule_delete",
        "runs" => "t3pt_runs",
        "recentRuns" => "t3pt_runs_recent",
        "run" | "getRun" => "t3pt_run_get",
        "startRun" => "t3pt_start_run",
        "pauseRun" => "t3pt_run_pause",
        "resumeRun" => "t3pt_run_resume",
        "stopRun" => "t3pt_run_stop",
        "killAll" => "t3pt_run_kill_all",
        "steerRun" | "run_steer" => "t3pt_run_steer",
        "tasks" => "t3pt_next_task",
        "observations" => "t3pt_observe",
        "events" => "t3pt_run_events",
        "gate" => "t3pt_gate",
        "report" => "t3pt_report",
        "documents" => "t3pt_documents",
        "ingestDoc" => "t3pt_ingest_doc",
        "findings" => "t3pt_findings",
        "finding" => "t3pt_finding",
        "updateFinding" => "t3pt_submit_finding",
        "waiveFinding" => "t3pt_finding_waive",
        "claims" => "t3pt_claims",
        "updateClaim" => "t3pt_submit_verdict",
        "inbox" => "t3pt_inbox",
        "askInbox" => "t3pt_inbox_ask",
        "answerInbox" => "t3pt_inbox_answer",
        "agents" => "t3pt_agents",
        "knowledgeSearch" => "t3pt_search",
        "promoteKnowledge" => "t3pt_knowledge_promote",
        "prompts" => "t3pt_prompts",
        "tests" => "t3pt_tests",
        "evalBugzoo" => "t3pt_eval_bugzoo",
        "chatThreads" => "t3pt_chat_threads",
        "sendChat" => "t3pt_chat_send",
        "syncStatus" => "t3pt_sync_status",
        "syncPush" => "t3pt_sync_push",
        "syncPull" => "t3pt_sync_pull",
        "syncDelete" => "t3pt_sync_delete",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use std::time::Duration;
    use t3rnel_power_testing_bus::Bus;
    use t3rnel_power_testing_core::InboxId;
    use t3rnel_power_testing_host::ports::{InboxError, InboxQuestion, OperatorInbox};
    use t3rnel_power_testing_store::Store;

    struct DummyInbox;
    #[async_trait]
    impl OperatorInbox for DummyInbox {
        async fn ask(&self, q: InboxQuestion) -> Result<InboxId, InboxError> { Ok(q.id) }
        async fn wait_answer(&self, _id: InboxId, _timeout: Duration) -> Result<Option<String>, InboxError> { Ok(None) }
        async fn open(&self) -> Result<Vec<InboxQuestion>, InboxError> { Ok(vec![]) }
    }

    struct MockSdk {
        role: Role,
    }
    #[async_trait]
    impl SdkCaller for MockSdk {
        async fn call(&self, method: &str, _args: Value) -> Result<Value, String> {
            let tool = resolve_sdk_tool(method);
            if is_mutating_mcp_tool(tool) && !self.role.can_mutate() {
                return Err(format!("forbidden: viewer cannot call {method}"));
            }
            Ok(json!({
                "surface": { "name": "web-provider" },
                "findings": [
                    { "id": "f1", "severity": "critical", "title": "Auth bypass" },
                    { "id": "f2", "severity": "low", "title": "Minor contrast" }
                ]
            }))
        }
    }

    #[tokio::test]
    async fn codemode_filters_sdk_results_enforces_limits_and_blocks_viewer_mutations() {
        let script = r#"
            const summary = await t3pt.latestSurfaceSummary({ project_id: "p1", surface: params.surface });
            const crit = summary.findings.filter(f => f.severity === "critical").map(f => f.title);
            return { surface: summary.surface.name, crit, count: crit.length };
        "#;
        let (res, steps, calls) = execute_script(
            script,
            json!({ "surface": "web-provider" }),
            &MockSdk { role: Role::Viewer },
        )
        .await
        .unwrap();
        assert_eq!(res["surface"], "web-provider");
        assert_eq!(res["count"], 1);
        assert_eq!(res["crit"][0], "Auth bypass");
        assert!(steps > 0);
        assert_eq!(calls, 1);

        // Viewer attempting mutation fails closed.
        let mut_err = execute_script(
            "return await t3pt.startRun({ project_id: 'p1', name: 'x' });",
            json!({}),
            &MockSdk { role: Role::Viewer },
        )
        .await
        .unwrap_err();
        assert!(mut_err.contains("forbidden"));

        // Infinite loop or step exhaustion is terminated deterministically.
        let big_arr: Vec<i32> = (0..600).collect();
        let loop_err = execute_script(
            "let c = 0; for (const x of params.items) { c = c + 1; } return c;",
            json!({ "items": big_arr }),
            &MockSdk { role: Role::Operator },
        )
        .await
        .unwrap_err();
        assert!(loop_err.contains("500"));

        let store = Store::connect_lazy("postgres://127.0.0.1:5432/t3pt").unwrap();
        let bus = Bus::new(store.clone());
        let state = ApiState::new(store, bus, std::sync::Arc::new(DummyInbox), None);
        let viewer_http = exec_codemode_with_role(
            &state,
            Role::Viewer,
            ExecCodeModeBody {
                script: "return await t3pt.createProject({ name: 'bad' });".into(),
                params: json!({}),
                read_only: false,
            },
        )
        .await;
        assert_eq!(viewer_http.unwrap_err().1, axum::http::StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn codemode_allows_uninitialized_decl_and_rejects_unsupported_loops() {
        let (res, _, _) = execute_script(
            "let r; r = 41; return r + 1;",
            json!({}),
            &MockSdk { role: Role::Operator },
        )
        .await
        .unwrap();
        assert_eq!(res, json!(42));

        let while_err = execute_script(
            "while (true) { break; }",
            json!({}),
            &MockSdk { role: Role::Operator },
        )
        .await
        .unwrap_err();
        assert!(while_err.contains("unsupported statement"));
    }
}
