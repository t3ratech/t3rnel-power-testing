//! Shared MCP tool-to-REST route mapping used by both stdio t3pt-mcp and hosted /mcp.

use crate::mcp_catalog::find_mcp_tool;
use serde_json::{json, Value};

#[derive(Debug, Clone, PartialEq)]
pub struct McpToolRoute {
    pub method: &'static str,
    pub path: String,
    pub body: Option<Value>,
}

#[derive(Debug, Clone)]
pub struct McpRouteError {
    pub code: i64,
    pub message: String,
}

impl McpRouteError {
    pub fn policy(msg: impl Into<String>) -> Self {
        Self {
            code: -32001,
            message: msg.into(),
        }
    }

    pub fn invalid_params(msg: impl Into<String>) -> Self {
        Self {
            code: -32602,
            message: msg.into(),
        }
    }
}

/// Validate `args` against the tool's published inputSchema: required keys
/// present and non-null, no undeclared keys, and declared JSON types honoured
/// (a string "false" is not a boolean). Both the hosted `/mcp` facade and the
/// stdio `t3pt-mcp` proxy funnel through `mcp_route_for_tool`, so enforcing
/// here holds every caller to the same contract.
fn validate_mcp_args(name: &str, args: &Value) -> Result<(), McpRouteError> {
    let Some(def) = find_mcp_tool(name) else {
        return Ok(());
    };
    let schema = &def.input_schema;
    let Some(obj) = args.as_object() else {
        return Err(McpRouteError::invalid_params(format!(
            "arguments for '{name}' must be a JSON object"
        )));
    };
    let props = schema
        .get("properties")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for key in obj.keys() {
        if !props.contains_key(key) {
            return Err(McpRouteError::invalid_params(format!(
                "unknown argument '{key}' for tool '{name}'"
            )));
        }
    }
    if let Some(required) = schema.get("required").and_then(Value::as_array) {
        for key in required.iter().filter_map(Value::as_str) {
            match obj.get(key) {
                None | Some(Value::Null) => {
                    return Err(McpRouteError::invalid_params(format!(
                        "missing required argument '{key}' for tool '{name}'"
                    )));
                }
                _ => {}
            }
        }
    }
    for (key, val) in obj {
        let Some(prop) = props.get(key) else { continue };
        let ty = prop.get("type").and_then(Value::as_str).unwrap_or("");
        let ok = match ty {
            "string" => val.is_string(),
            "integer" => val.as_i64().is_some() || val.as_u64().is_some(),
            "number" => val.is_number(),
            "boolean" => val.is_boolean(),
            "object" => val.is_object(),
            "array" => val.is_array(),
            _ => true,
        };
        if !ok {
            return Err(McpRouteError::invalid_params(format!(
                "argument '{key}' for tool '{name}' must be {ty}, got {}",
                match val {
                    Value::Null => "null".to_string(),
                    Value::Bool(_) => "boolean".to_string(),
                    Value::Number(_) => "number".to_string(),
                    Value::String(_) => "string".to_string(),
                    Value::Array(_) => "array".to_string(),
                    Value::Object(_) => "object".to_string(),
                }
            )));
        }
        if let Some(variants) = prop.get("enum").and_then(Value::as_array) {
            if !variants.iter().any(|v| v == val) {
                return Err(McpRouteError::invalid_params(format!(
                    "argument '{key}' for tool '{name}' must be one of {variants:?}"
                )));
            }
        }
    }
    Ok(())
}

pub fn mcp_route_for_tool(name: &str, args: &Value) -> Result<McpToolRoute, McpRouteError> {
    validate_mcp_args(name, args)?;
    let s = |k: &str| args.get(k).and_then(|v| v.as_str()).map(String::from);
    let i = |k: &str| args.get(k).and_then(|v| v.as_i64());
    let b = |k: &str| args.get(k).and_then(|v| v.as_bool());

    if name == "t3pt_act" {
        if let Some(ac) = s("action_class") {
            if ac.trim().eq_ignore_ascii_case("hostile") {
                return Err(McpRouteError::policy(
                    "refusing hostile action execution via MCP tool boundary",
                ));
            }
        }
    }

    let (method, path, body) = match name {
        "t3pt_health" => ("GET", "/api/v1/health".into(), None),
        "t3pt_version" => ("GET", "/api/v1/version".into(), None),
        "t3pt_probes" => ("GET", "/api/v1/system/probes".into(), None),
        "t3pt_doctor" => ("GET", "/api/v1/system/doctor".into(), None),
        "t3pt_vault_list" => ("GET", "/api/v1/vault".into(), None),
        "t3pt_vault_upsert" => (
            "POST",
            "/api/v1/vault".into(),
            Some(json!({
                "name": s("name").unwrap_or_default(),
                "secret": s("secret").unwrap_or_default(),
                "provider": s("provider").unwrap_or_else(|| "openai".into()),
            })),
        ),
        "t3pt_vault_delete" => (
            "DELETE",
            format!("/api/v1/vault/{}", urlenc(&s("name").unwrap_or_default())),
            None,
        ),
        "t3pt_settings_list" => ("GET", "/api/v1/settings".into(), None),
        "t3pt_settings_set" => (
            "PUT",
            format!("/api/v1/settings/{}", urlenc(&s("key").unwrap_or_default())),
            Some(json!({ "value": s("value").unwrap_or_default() })),
        ),
        "t3pt_settings_delete" => (
            "DELETE",
            format!("/api/v1/settings/{}", urlenc(&s("key").unwrap_or_default())),
            None,
        ),

        "t3pt_projects" => ("GET", "/api/v1/projects".into(), None),
        "t3pt_project_get" => (
            "GET",
            format!("/api/v1/projects/{}", urlenc(&s("project_id").unwrap_or_default())),
            None,
        ),
        "t3pt_project_create" => (
            "POST",
            "/api/v1/projects".into(),
            Some(json!({
                "name": s("name").unwrap_or_default(),
                "description": s("description").unwrap_or_default(),
                "config": args.get("config").cloned(),
            })),
        ),
        "t3pt_project_update" => (
            "PATCH",
            format!("/api/v1/projects/{}", urlenc(&s("project_id").unwrap_or_default())),
            Some(json!({ "config": args.get("config").cloned() })),
        ),
        "t3pt_project_pin_baseline" => (
            "POST",
            format!(
                "/api/v1/projects/{}/baseline",
                urlenc(&s("project_id").unwrap_or_default())
            ),
            Some(json!({ "run_id": s("run_id") })),
        ),
        "t3pt_scope_verify" => (
            "POST",
            format!(
                "/api/v1/projects/{}/scope/verify",
                urlenc(&s("project_id").unwrap_or_default())
            ),
            Some(json!({
                "target_url": s("target_url").unwrap_or_default(),
                "mode": s("mode").unwrap_or_else(|| "well_known".into()),
                "expected_token": s("expected_token"),
                "env": s("env"),
                "hours": i("hours").unwrap_or(24),
            })),
        ),
        "t3pt_ratings" => {
            let q = s("run_id")
                .map(|r| format!("?run_id={}", urlenc(&r)))
                .unwrap_or_default();
            (
                "GET",
                format!(
                    "/api/v1/projects/{}/ratings{}",
                    urlenc(&s("project_id").unwrap_or_default()),
                    q
                ),
                None,
            )
        }

        "t3pt_surfaces" => (
            "GET",
            format!(
                "/api/v1/projects/{}/surfaces",
                urlenc(&s("project_id").unwrap_or_default())
            ),
            None,
        ),
        "t3pt_surface_create" => (
            "POST",
            format!(
                "/api/v1/projects/{}/surfaces",
                urlenc(&s("project_id").unwrap_or_default())
            ),
            Some(json!({
                "name": s("name").unwrap_or_default(),
                "kind": s("kind").unwrap_or_else(|| "web_consumer".into()),
                "base": s("base"),
                "package": s("package"),
                "driver": s("driver"),
                "env": s("env").unwrap_or_else(|| "local".into()),
                "proxy": b("proxy").unwrap_or(false),
            })),
        ),
        "t3pt_surface_update" => (
            "PATCH",
            format!(
                "/api/v1/projects/{}/surfaces/{}",
                urlenc(&s("project_id").unwrap_or_default()),
                urlenc(&s("surface_id").unwrap_or_default())
            ),
            Some(json!({
                "name": s("name"),
                "kind": s("kind"),
                "base": s("base"),
                "package": s("package"),
                "driver": s("driver"),
                "env": s("env"),
                "proxy": b("proxy"),
            })),
        ),
        "t3pt_latest_surface_summary" => {
            let surface = s("surface")
                .or_else(|| s("surface_id"))
                .unwrap_or_default();
            if surface.is_empty() {
                return Err(McpRouteError::invalid_params(
                    "requires 'surface' or 'surface_id'",
                ));
            }
            (
                "GET",
                format!(
                    "/api/v1/projects/{}/surfaces/{}/latest-summary",
                    urlenc(&s("project_id").unwrap_or_default()),
                    urlenc(&surface)
                ),
                None,
            )
        }
        "t3pt_personas" => (
            "GET",
            format!(
                "/api/v1/projects/{}/personas",
                urlenc(&s("project_id").unwrap_or_default())
            ),
            None,
        ),
        "t3pt_persona_create" => (
            "POST",
            format!(
                "/api/v1/projects/{}/personas",
                urlenc(&s("project_id").unwrap_or_default())
            ),
            Some(json!({
                "name": s("name").unwrap_or_default(),
                "role": s("role"),
                "credential_refs": args.get("credential_refs").cloned().unwrap_or(json!([])),
                "locale": s("locale"),
                "theme": s("theme"),
                "viewport": s("viewport"),
                "notes": s("notes"),
            })),
        ),
        "t3pt_journeys" => (
            "GET",
            format!(
                "/api/v1/projects/{}/journeys",
                urlenc(&s("project_id").unwrap_or_default())
            ),
            None,
        ),
        "t3pt_journey_create" => (
            "POST",
            format!(
                "/api/v1/projects/{}/journeys",
                urlenc(&s("project_id").unwrap_or_default())
            ),
            Some(json!({
                "name": s("name").unwrap_or_default(),
                "variant": s("variant").unwrap_or_else(|| "happy".into()),
                "intent": s("intent"),
                "steps": args.get("steps").cloned().unwrap_or(json!([])),
                "claim_ids": args.get("claim_ids").cloned().unwrap_or(json!([])),
            })),
        ),
        "t3pt_act" => (
            "POST",
            format!(
                "/api/v1/journeys/{}/run",
                urlenc(&s("journey_id").unwrap_or_default())
            ),
            Some(json!({ "run_id": s("run_id") })),
        ),

        "t3pt_schedules" => (
            "GET",
            format!(
                "/api/v1/projects/{}/schedules",
                urlenc(&s("project_id").unwrap_or_default())
            ),
            None,
        ),
        "t3pt_schedule_create" => (
            "POST",
            format!(
                "/api/v1/projects/{}/schedules",
                urlenc(&s("project_id").unwrap_or_default())
            ),
            Some(json!({
                "name": s("name").unwrap_or_default(),
                "cron_expr": s("cron_expr"),
                "interval_secs": i("interval_secs"),
                "max_cycles": i("max_cycles").unwrap_or(12),
                "enabled": b("enabled").unwrap_or(true),
            })),
        ),
        "t3pt_schedule_toggle" => (
            "PATCH",
            format!("/api/v1/schedules/{}", urlenc(&s("id").unwrap_or_default())),
            Some(json!({ "enabled": b("enabled").unwrap_or(true) })),
        ),
        "t3pt_schedule_delete" => (
            "DELETE",
            format!("/api/v1/schedules/{}", urlenc(&s("id").unwrap_or_default())),
            None,
        ),

        "t3pt_runs_recent" => ("GET", "/api/v1/runs".into(), None),
        "t3pt_runs" => (
            "GET",
            format!(
                "/api/v1/projects/{}/runs",
                urlenc(&s("project_id").unwrap_or_default())
            ),
            None,
        ),
        "t3pt_run_get" => (
            "GET",
            format!("/api/v1/runs/{}", urlenc(&s("run_id").unwrap_or_default())),
            None,
        ),
        "t3pt_run_create" => (
            "POST",
            format!(
                "/api/v1/projects/{}/runs",
                urlenc(&s("project_id").unwrap_or_default())
            ),
            Some(json!({
                "name": s("name").unwrap_or_default(),
                "max_cycles": i("max_cycles").unwrap_or(12),
                "auto_start": b("auto_start").unwrap_or(false),
                "config": args.get("config").cloned(),
            })),
        ),
        "t3pt_start_run" => (
            "POST",
            format!(
                "/api/v1/projects/{}/runs",
                urlenc(&s("project_id").unwrap_or_default())
            ),
            Some(json!({
                "name": s("name").unwrap_or_default(),
                "max_cycles": i("max_cycles").unwrap_or(12),
                "auto_start": true,
                "config": args.get("config").cloned(),
            })),
        ),
        "t3pt_run_start" => (
            "POST",
            format!("/api/v1/runs/{}/start", urlenc(&s("run_id").unwrap_or_default())),
            Some(json!({})),
        ),
        "t3pt_run_pause" => (
            "POST",
            format!("/api/v1/runs/{}/pause", urlenc(&s("run_id").unwrap_or_default())),
            Some(json!({})),
        ),
        "t3pt_run_resume" => (
            "POST",
            format!("/api/v1/runs/{}/resume", urlenc(&s("run_id").unwrap_or_default())),
            Some(json!({})),
        ),
        "t3pt_run_stop" => (
            "POST",
            format!("/api/v1/runs/{}/stop", urlenc(&s("run_id").unwrap_or_default())),
            Some(json!({})),
        ),
        "t3pt_run_kill_all" => ("POST", "/api/v1/kill".into(), Some(json!({}))),
        "t3pt_run_state" => (
            "POST",
            format!("/api/v1/runs/{}/state", urlenc(&s("run_id").unwrap_or_default())),
            Some(json!({ "state": s("state").unwrap_or_default(), "cycle": i("cycle") })),
        ),
        "t3pt_run_steer" => (
            "POST",
            format!("/api/v1/runs/{}/steer", urlenc(&s("run_id").unwrap_or_default())),
            Some(json!({
                "message": s("message").unwrap_or_default(),
                "role": s("role"),
                "surface_id": s("surface_id"),
                "issued_by": s("issued_by").unwrap_or_else(|| "mcp-operator".into()),
            })),
        ),
        "t3pt_next_task" => (
            "GET",
            format!("/api/v1/runs/{}/tasks", urlenc(&s("run_id").unwrap_or_default())),
            None,
        ),
        "t3pt_observe" => {
            let mut qs = Vec::new();
            if let Some(sid) = s("surface_id") {
                qs.push(format!("surface_id={}", urlenc(&sid)));
            }
            if let Some(lim) = i("limit") {
                qs.push(format!("limit={}", lim));
            }
            let suffix = if qs.is_empty() { String::new() } else { format!("?{}", qs.join("&")) };
            (
                "GET",
                format!("/api/v1/runs/{}/observations{}", urlenc(&s("run_id").unwrap_or_default()), suffix),
                None,
            )
        }
        "t3pt_run_findings" => (
            "GET",
            format!("/api/v1/runs/{}/findings", urlenc(&s("run_id").unwrap_or_default())),
            None,
        ),
        "t3pt_run_events" => (
            "GET",
            format!(
                "/api/v1/runs/{}/events?since_seq={}&limit={}",
                urlenc(&s("run_id").unwrap_or_default()),
                i("since_seq").unwrap_or(0),
                i("limit").unwrap_or(200)
            ),
            None,
        ),
        "t3pt_gate" => (
            "GET",
            format!("/api/v1/runs/{}/gate", urlenc(&s("run_id").unwrap_or_default())),
            None,
        ),
        "t3pt_report" | "t3pt_run_report" => {
            let fmt = s("format").unwrap_or_else(|| "json".into()).to_ascii_lowercase();
            if !matches!(fmt.as_str(), "json" | "md" | "markdown" | "html" | "sarif" | "junit" | "xml") {
                return Err(McpRouteError::invalid_params(
                    "unsupported report format; expected json, md, html, sarif, or junit",
                ));
            }
            (
                "GET",
                format!(
                    "/api/v1/runs/{}/report?format={}",
                    urlenc(&s("run_id").unwrap_or_default()),
                    urlenc(&fmt)
                ),
                None,
            )
        }
        "t3pt_artefact_get" => (
            "GET",
            format!("/api/v1/artefacts/{}", urlenc(&s("sha").unwrap_or_default())),
            None,
        ),

        "t3pt_documents" => (
            "GET",
            format!("/api/v1/projects/{}/documents", urlenc(&s("project_id").unwrap_or_default())),
            None,
        ),
        "t3pt_document_spans" => (
            "GET",
            format!("/api/v1/documents/{}/spans", urlenc(&s("document_id").unwrap_or_default())),
            None,
        ),
        "t3pt_ingest_doc" => (
            "POST",
            format!("/api/v1/projects/{}/documents", urlenc(&s("project_id").unwrap_or_default())),
            Some(json!({
                "title": s("title").unwrap_or_default(),
                "doc_type": s("doc_type"),
                "body": s("body").unwrap_or_default(),
                "source_uri": s("source_uri").unwrap_or_else(|| "mcp".into()),
                "extract_claims": b("extract_claims").unwrap_or(true),
            })),
        ),
        "t3pt_findings" => {
            let mut qs = Vec::new();
            for k in ["status", "surface_id", "run_id", "severity"] {
                if let Some(v) = s(k) {
                    qs.push(format!("{k}={}", urlenc(&v)));
                }
            }
            let suffix = if qs.is_empty() { String::new() } else { format!("?{}", qs.join("&")) };
            (
                "GET",
                format!("/api/v1/projects/{}/findings{}", urlenc(&s("project_id").unwrap_or_default()), suffix),
                None,
            )
        }
        "t3pt_finding" => (
            "GET",
            format!("/api/v1/findings/{}", urlenc(&s("id").unwrap_or_default())),
            None,
        ),
        "t3pt_submit_finding" | "t3pt_finding_set" => (
            "PATCH",
            format!("/api/v1/findings/{}", urlenc(&s("id").unwrap_or_default())),
            Some(json!({ "status": s("status"), "severity": s("severity"), "note": s("note") })),
        ),
        "t3pt_finding_report" => (
            "POST",
            format!("/api/v1/projects/{}/findings", urlenc(&s("project_id").unwrap_or_default())),
            Some(json!({
                "title": s("title").unwrap_or_default(),
                "description": s("description").unwrap_or_default(),
                "severity": s("severity"),
                "repro": args.get("repro").cloned().unwrap_or_else(|| json!([])),
            })),
        ),
        "t3pt_finding_note" => (
            "POST",
            format!("/api/v1/findings/{}/notes", urlenc(&s("id").unwrap_or_default())),
            Some(json!({ "note": s("note").unwrap_or_default() })),
        ),
        "t3pt_finding_waive" => (
            "POST",
            format!("/api/v1/findings/{}/waive", urlenc(&s("id").unwrap_or_default())),
            Some(json!({
                "reason": s("reason").unwrap_or_default(),
                "waived_by": s("waived_by").unwrap_or_else(|| "mcp-operator".into()),
            })),
        ),
        "t3pt_claims" => {
            let mut qs = Vec::new();
            for k in ["verdict", "surface_id"] {
                if let Some(v) = s(k) {
                    qs.push(format!("{k}={}", urlenc(&v)));
                }
            }
            let suffix = if qs.is_empty() { String::new() } else { format!("?{}", qs.join("&")) };
            (
                "GET",
                format!("/api/v1/projects/{}/claims{}", urlenc(&s("project_id").unwrap_or_default()), suffix),
                None,
            )
        }
        "t3pt_claim_get" => (
            "GET",
            format!("/api/v1/claims/{}", urlenc(&s("id").unwrap_or_default())),
            None,
        ),
        "t3pt_submit_verdict" | "t3pt_claim_verdict" => (
            "PATCH",
            format!("/api/v1/claims/{}", urlenc(&s("id").unwrap_or_default())),
            Some(json!({
                "verdict": s("verdict").unwrap_or_default(),
                "reason": s("reason"),
                "covered_by": args.get("covered_by").cloned().unwrap_or(json!([])),
            })),
        ),

        "t3pt_inbox" => {
            let mut qs = Vec::new();
            for k in ["project_id", "status"] {
                if let Some(v) = s(k) {
                    qs.push(format!("{k}={}", urlenc(&v)));
                }
            }
            let suffix = if qs.is_empty() { String::new() } else { format!("?{}", qs.join("&")) };
            ("GET", format!("/api/v1/inbox{}", suffix), None)
        }
        "t3pt_inbox_ask" => (
            "POST",
            "/api/v1/inbox".into(),
            Some(json!({
                "project_id": s("project_id").unwrap_or_default(),
                "question": s("question").unwrap_or_default(),
                "run_id": s("run_id"),
                "blocking": b("blocking").unwrap_or(false),
                "options": args.get("options").cloned().unwrap_or(json!([])),
            })),
        ),
        "t3pt_inbox_answer" => (
            "POST",
            format!("/api/v1/inbox/{}/answer", urlenc(&s("id").unwrap_or_default())),
            Some(json!({ "answer": s("answer").unwrap_or_default() })),
        ),
        "t3pt_agents" => ("GET", "/api/v1/agents".into(), None),
        "t3pt_knowledge_list" => (
            "GET",
            format!("/api/v1/knowledge?project_id={}", urlenc(&s("project_id").unwrap_or_default())),
            None,
        ),
        "t3pt_search" => (
            "GET",
            format!(
                "/api/v1/knowledge/search?project_id={}&q={}&limit={}",
                urlenc(&s("project_id").unwrap_or_default()),
                urlenc(&s("q").unwrap_or_default()),
                i("limit").unwrap_or(10)
            ),
            None,
        ),
        "t3pt_knowledge_promote" => (
            "POST",
            "/api/v1/knowledge/promote".into(),
            Some(json!({
                "project_id": s("project_id").unwrap_or_default(),
                "title": s("title").unwrap_or_default(),
                "body": s("body").unwrap_or_default(),
                "tags": args.get("tags").cloned().unwrap_or(json!([])),
                "diff": s("diff"),
                "write_to_pack": b("write_to_pack").unwrap_or(false),
            })),
        ),
        "t3pt_prompts" => {
            let q = s("subject").map(|x| format!("?subject={}", urlenc(&x))).unwrap_or_default();
            ("GET", format!("/api/v1/prompts{}", q), None)
        }
        "t3pt_prompts_active" => ("GET", "/api/v1/prompts/active".into(), None),
        "t3pt_prompt_propose" => (
            "POST",
            "/api/v1/prompts/proposals".into(),
            Some(json!({ "subject": s("subject").unwrap_or_default(), "body": s("body").unwrap_or_default(), "proposed_by": s("proposed_by") })),
        ),
        "t3pt_prompt_approve" => (
            "POST",
            format!("/api/v1/prompts/{}/approve", urlenc(&s("id").unwrap_or_default())),
            Some(json!({ "decided_by": s("decided_by") })),
        ),
        "t3pt_prompt_reject" => (
            "POST",
            format!("/api/v1/prompts/{}/reject", urlenc(&s("id").unwrap_or_default())),
            Some(json!({ "decided_by": s("decided_by") })),
        ),

        "t3pt_tests" => (
            "GET",
            format!("/api/v1/tests?project_id={}", urlenc(&s("project_id").unwrap_or_default())),
            None,
        ),
        "t3pt_emit_test" => (
            "POST",
            "/api/v1/tests".into(),
            Some(json!({
                "project_id": s("project_id").unwrap_or_default(),
                "name": s("name").unwrap_or_default(),
                "emitter": s("emitter").unwrap_or_else(|| "playwright".into()),
                "repo_path": s("repo_path").unwrap_or_default(),
                "rel_path": s("rel_path").unwrap_or_default(),
                "claim_ids": args.get("claim_ids").cloned().unwrap_or(json!([])),
                "journey_id": s("journey_id"),
            })),
        ),
        "t3pt_test_sabotage" => (
            "POST",
            format!("/api/v1/tests/{}/sabotage", urlenc(&s("id").unwrap_or_default())),
            Some(json!({ "project_id": s("project_id").unwrap_or_default(), "source": s("source") })),
        ),
        "t3pt_eval_bugzoo" => (
            "POST",
            "/api/v1/eval/bugzoo".into(),
            Some(json!({ "mode": s("mode").unwrap_or_else(|| "defective".into()) })),
        ),
        "t3pt_interposer_rules" => ("GET", "/api/v1/interposer/rules".into(), None),
        "t3pt_interposer_rule_create" => (
            "POST",
            "/api/v1/interposer/rules".into(),
            Some(json!({
                "host": s("host").unwrap_or_default(),
                "path_regex": s("path_regex"),
                "headers": args.get("headers").cloned().unwrap_or(json!({})),
                "persona": s("persona"),
            })),
        ),
        "t3pt_interposer_rule_delete" => (
            "DELETE",
            format!("/api/v1/interposer/rules/{}", i("id").unwrap_or_default()),
            None,
        ),
        "t3pt_interposer_requests" => (
            "GET",
            format!("/api/v1/interposer/requests?limit={}", i("limit").unwrap_or(100)),
            None,
        ),
        "t3pt_chat_threads" => {
            let q = s("project_id").map(|p| format!("?project_id={}", urlenc(&p))).unwrap_or_default();
            ("GET", format!("/api/v1/chat/threads{}", q), None)
        }
        "t3pt_chat_thread_create" => (
            "POST",
            "/api/v1/chat/threads".into(),
            Some(json!({
                "project_id": s("project_id"),
                "run_id": s("run_id"),
                "title": s("title").unwrap_or_else(|| "Operator session".into()),
            })),
        ),
        "t3pt_chat_messages" => (
            "GET",
            format!("/api/v1/chat/threads/{}/messages", urlenc(&s("thread_id").unwrap_or_default())),
            None,
        ),
        "t3pt_chat_send" => (
            "POST",
            format!("/api/v1/chat/threads/{}/messages", urlenc(&s("thread_id").unwrap_or_default())),
            Some(json!({
                "body": s("body").unwrap_or_default(),
                "role_target": s("role_target"),
                "project_id": s("project_id"),
                "run_id": s("run_id"),
            })),
        ),

        "t3pt_sync_status" => {
            let q = s("project_id").map(|p| format!("?project_id={}", urlenc(&p))).unwrap_or_default();
            ("GET", format!("/api/v1/sync/status{}", q), None)
        }
        "t3pt_sync_push" => (
            "POST",
            "/api/v1/sync/push".into(),
            Some(json!({
                "project_id": s("project_id").unwrap_or_default(),
                "cloud_project_id": s("cloud_project_id"),
                "stack_tag": s("stack_tag"),
            })),
        ),
        "t3pt_sync_pull" => (
            "POST",
            "/api/v1/sync/pull".into(),
            Some(json!({
                "project_id": s("project_id").unwrap_or_default(),
                "cloud_project_id": s("cloud_project_id"),
                "stack_tag": s("stack_tag"),
                "limit": i("limit"),
            })),
        ),
        "t3pt_sync_delete" => (
            "POST",
            "/api/v1/sync/delete".into(),
            Some(json!({
                "project_id": s("project_id").unwrap_or_default(),
                "filter": args.get("filter").cloned().unwrap_or(Value::Null),
            })),
        ),
        "t3pt_code" => (
            "POST",
            "/api/v1/codemode/exec".into(),
            Some(json!({
                "script": s("script").unwrap_or_default(),
                "params": args.get("params").cloned().unwrap_or(json!({})),
            })),
        ),
        _ => return Err(McpRouteError::invalid_params("unknown tool")),
    };

    Ok(McpToolRoute { method, path, body })
}

pub fn urlenc(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "-._~".contains(c) {
                c.to_string()
            } else {
                format!("%{:02X}", c as u32)
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_validation_rejects_missing_required_unknown_and_mistyped_args() {
        // Missing required: used to fall through to "/api/v1/projects/" (list).
        let err = mcp_route_for_tool("t3pt_project_get", &json!({})).unwrap_err();
        assert_eq!(err.code, -32602);
        assert!(err.message.contains("project_id"), "{}", err.message);

        // Unknown argument refused by name.
        let err = mcp_route_for_tool(
            "t3pt_findings",
            &json!({"project_id": "p1", "bogus_arg": 1}),
        )
        .unwrap_err();
        assert!(err.message.contains("bogus_arg"), "{}", err.message);

        // Boolean given as a string is refused, not coerced to true.
        let err = mcp_route_for_tool(
            "t3pt_run_create",
            &json!({"project_id": "p1", "name": "r", "auto_start": "false"}),
        )
        .unwrap_err();
        assert!(err.message.contains("auto_start"), "{}", err.message);

        // Integer given as a string is refused.
        let err = mcp_route_for_tool(
            "t3pt_run_create",
            &json!({"project_id": "p1", "name": "r", "max_cycles": "12"}),
        )
        .unwrap_err();
        assert!(err.message.contains("max_cycles"), "{}", err.message);

        // Null for a required argument is refused.
        let err = mcp_route_for_tool(
            "t3pt_run_start",
            &json!({"run_id": null}),
        )
        .unwrap_err();
        assert!(err.message.contains("run_id"), "{}", err.message);

        // Well-formed calls still route.
        let ok = mcp_route_for_tool(
            "t3pt_run_create",
            &json!({"project_id": "p1", "name": "r", "auto_start": false, "max_cycles": 3}),
        )
        .unwrap();
        assert_eq!(ok.method, "POST");
    }

    #[test]
    fn latest_surface_summary_accepts_surface_or_surface_id() {
        let by_slug = mcp_route_for_tool(
            "t3pt_latest_surface_summary",
            &json!({"project_id": "p1", "surface": "web-provider"}),
        )
        .unwrap();
        assert!(by_slug.path.ends_with("/surfaces/web-provider/latest-summary"));

        let by_id = mcp_route_for_tool(
            "t3pt_latest_surface_summary",
            &json!({"project_id": "p1", "surface_id": "s1"}),
        )
        .unwrap();
        assert!(by_id.path.ends_with("/surfaces/s1/latest-summary"));

        let err = mcp_route_for_tool(
            "t3pt_latest_surface_summary",
            &json!({"project_id": "p1"}),
        )
        .unwrap_err();
        assert!(err.message.contains("surface"), "{}", err.message);
    }
}
