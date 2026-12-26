//! Shared MCP tool catalog with annotations, output schemas, and operator/full profiles.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum McpProfile {
    Operator,
    #[default]
    Full,
}

impl McpProfile {
    pub fn parse(raw: &str) -> Self {
        if raw.trim().eq_ignore_ascii_case("operator") {
            Self::Operator
        } else {
            Self::Full
        }
    }
}

#[derive(Debug, Clone)]
pub struct McpToolDef {
    pub name: &'static str,
    pub description: &'static str,
    pub operator_profile: bool,
    pub read_only: bool,
    pub destructive: bool,
    pub idempotent: bool,
    pub open_world: bool,
    pub input_schema: Value,
    pub output_schema: Value,
}

impl McpToolDef {
    pub fn to_mcp_json(&self) -> Value {
        json!({
            "name": self.name,
            "description": self.description,
            "inputSchema": self.input_schema,
            "outputSchema": self.output_schema,
            "annotations": {
                "readOnlyHint": self.read_only,
                "destructiveHint": self.destructive,
                "idempotentHint": self.idempotent,
                "openWorldHint": self.open_world,
            }
        })
    }
}

fn s() -> Value {
    json!({"type": "string"})
}
fn i() -> Value {
    json!({"type": "integer"})
}
fn b() -> Value {
    json!({"type": "boolean"})
}
fn obj() -> Value {
    json!({"type": "object"})
}
fn arr_s() -> Value {
    json!({"type": "array", "items": {"type": "string"}})
}

fn schema_obj(props: Vec<(&str, Value)>, req: &[&str]) -> Value {
    let mut map = serde_json::Map::new();
    for (k, v) in props {
        map.insert(k.to_string(), v);
    }
    let mut schema = json!({
        "type": "object",
        "properties": map,
        "additionalProperties": false
    });
    if !req.is_empty() {
        schema["required"] = json!(req);
    }
    schema
}

fn ro(
    name: &'static str,
    description: &'static str,
    op: bool,
    input_schema: Value,
    out_keys: &[&str],
) -> McpToolDef {
    McpToolDef {
        name,
        description,
        operator_profile: op,
        read_only: true,
        destructive: false,
        idempotent: true,
        open_world: false,
        input_schema,
        output_schema: obj_out(out_keys),
    }
}

fn wr(
    name: &'static str,
    description: &'static str,
    op: bool,
    destructive: bool,
    open_world: bool,
    input_schema: Value,
    out_keys: &[&str],
) -> McpToolDef {
    McpToolDef {
        name,
        description,
        operator_profile: op,
        read_only: false,
        destructive,
        idempotent: false,
        open_world,
        input_schema,
        output_schema: obj_out(out_keys),
    }
}

fn obj_out(keys: &[&str]) -> Value {
    if keys.is_empty() {
        return json!({"type": "object"});
    }
    let mut map = serde_json::Map::new();
    for k in keys {
        map.insert((*k).to_string(), json!({}));
    }
    json!({"type": "object", "properties": map})
}

pub fn mcp_catalog() -> Vec<McpToolDef> {
    vec![
        // ---- System / Diagnostics / Vault / Settings ----
        ro("t3pt_health", "API and database health check", true, schema_obj(vec![], &[]), &["status", "backend", "version"]),
        ro("t3pt_version", "Engine build version and backend metadata", false, schema_obj(vec![], &[]), &["name", "version", "api_version"]),
        ro("t3pt_probes", "Probe browser, ADB, Artemis, encrypted vault, and LLM readiness", true, schema_obj(vec![], &[]), &["database", "security", "llm", "drivers"]),
        ro("t3pt_doctor", "Run detailed host diagnostics across database, vault, git, docker, and drivers", true, schema_obj(vec![], &[]), &["ok", "checks", "drivers"]),
        ro("t3pt_vault_list", "List encrypted vault secret metadata without plaintext", false, schema_obj(vec![], &[]), &["entries"]),
        wr("t3pt_vault_upsert", "Seal a credential or API key into the encrypted vault", false, false, false, schema_obj(vec![("name", s()), ("secret", s()), ("provider", s())], &["name", "secret"]), &["entry"]),
        wr("t3pt_vault_delete", "Delete a vault entry by name", false, true, false, schema_obj(vec![("name", s())], &["name"]), &["deleted"]),
        ro("t3pt_settings_list", "List allowlisted non-secret runtime settings and active values", false, schema_obj(vec![], &[]), &["allowlist", "settings", "persisted", "active"]),
        wr("t3pt_settings_set", "Update an allowlisted non-secret runtime setting", false, false, false, schema_obj(vec![("key", s()), ("value", s())], &["key", "value"]), &["ok", "key", "value"]),
        wr("t3pt_settings_delete", "Delete an allowlisted setting override and revert to default", false, true, false, schema_obj(vec![("key", s())], &["key"]), &["deleted", "key"]),

        // ---- Projects / Baseline / Scope / Ratings ----
        ro("t3pt_projects", "List all verification projects", true, schema_obj(vec![], &[]), &["projects"]),
        ro("t3pt_project_get", "Get one project by ID", true, schema_obj(vec![("project_id", s())], &["project_id"]), &["id", "name", "config"]),
        wr("t3pt_project_create", "Create a new verification project", true, false, false, schema_obj(vec![("name", s()), ("description", s()), ("config", obj())], &["name"]), &["id", "name"]),
        wr("t3pt_project_update", "Update project configuration JSON", false, false, false, schema_obj(vec![("project_id", s()), ("config", obj())], &["project_id", "config"]), &["id", "config"]),
        wr("t3pt_project_pin_baseline", "Pin or clear the baseline run for regression comparisons", false, false, false, schema_obj(vec![("project_id", s()), ("run_id", s())], &["project_id"]), &["project", "baseline_run_id"]),
        wr("t3pt_scope_verify", "Verify target domain ownership (.well-known / DNS TXT) or issue scope attestation", false, false, true, schema_obj(vec![("project_id", s()), ("target_url", s()), ("mode", s()), ("expected_token", s()), ("env", s()), ("hours", i())], &["project_id", "target_url"]), &["project_id", "verified"]),
        ro("t3pt_ratings", "Compute the 10-category rating cube and baseline delta for a project", true, schema_obj(vec![("project_id", s()), ("run_id", s())], &["project_id"]), &["overall_grade", "overall_score", "insufficient_data", "cells"]),

        // ---- Surfaces / Personas / Journeys ----
        ro("t3pt_surfaces", "List target surfaces for a project", true, schema_obj(vec![("project_id", s())], &["project_id"]), &["surfaces"]),
        wr("t3pt_surface_create", "Create a target surface for a project", true, false, false, schema_obj(vec![("project_id", s()), ("name", s()), ("kind", s()), ("base", s()), ("package", s()), ("driver", s()), ("env", s()), ("proxy", b())], &["project_id", "name"]), &["id", "name", "kind"]),
        wr("t3pt_surface_update", "Update a target surface URL, driver, kind, or environment", false, false, false, schema_obj(vec![("project_id", s()), ("surface_id", s()), ("name", s()), ("kind", s()), ("base", s()), ("package", s()), ("driver", s()), ("env", s()), ("proxy", b())], &["project_id", "surface_id"]), &["id", "name"]),
        ro("t3pt_latest_surface_summary", "Fetch latest run, observations, findings, claims, and ratings scoped to a surface (by UUID or name/kind slug)", true, schema_obj(vec![("project_id", s()), ("surface", s()), ("surface_id", s())], &["project_id"]), &["surface", "latest_run", "observations", "findings", "claims", "rating_cells", "counts"]),
        ro("t3pt_personas", "List configured personas for a project", false, schema_obj(vec![("project_id", s())], &["project_id"]), &["personas"]),
        wr("t3pt_persona_create", "Create a persona for multi-role verification", false, false, false, schema_obj(vec![("project_id", s()), ("name", s()), ("role", s()), ("credential_refs", arr_s()), ("locale", s()), ("theme", s()), ("viewport", s()), ("notes", s())], &["project_id", "name"]), &["id", "name"]),
        ro("t3pt_journeys", "List synthesized journeys for a project", false, schema_obj(vec![("project_id", s())], &["project_id"]), &["journeys"]),
        wr("t3pt_journey_create", "Create or upsert a verification journey", false, false, false, schema_obj(vec![("project_id", s()), ("name", s()), ("variant", s()), ("intent", s()), ("steps", json!({"type": "array"})), ("claim_ids", arr_s())], &["project_id", "name"]), &["id", "name"]),
        wr("t3pt_act", "Execute a non-hostile verification journey", false, false, true, schema_obj(vec![("journey_id", s()), ("run_id", s()), ("action_class", s())], &["journey_id"]), &["journey_id", "run_id", "verified", "trace"]),

        // ---- Schedules ----
        ro("t3pt_schedules", "List scheduled runs for a project", false, schema_obj(vec![("project_id", s())], &["project_id"]), &["schedules"]),
        wr("t3pt_schedule_create", "Create a recurring run schedule (cron or interval)", false, false, false, schema_obj(vec![("project_id", s()), ("name", s()), ("cron_expr", s()), ("interval_secs", i()), ("max_cycles", i()), ("enabled", b())], &["project_id", "name"]), &["schedule"]),
        wr("t3pt_schedule_toggle", "Enable or pause a schedule", false, false, false, schema_obj(vec![("id", s()), ("enabled", b())], &["id", "enabled"]), &["schedule"]),
        wr("t3pt_schedule_delete", "Delete a scheduled run", false, true, false, schema_obj(vec![("id", s())], &["id"]), &["ok"]),

        // ---- Runs / Control / Steering / Reports ----
        ro("t3pt_runs_recent", "List recent verification runs across all projects", true, schema_obj(vec![], &[]), &["runs"]),
        ro("t3pt_runs", "List runs for a project", true, schema_obj(vec![("project_id", s())], &["project_id"]), &["runs"]),
        ro("t3pt_run_get", "Get detailed status of one run", true, schema_obj(vec![("run_id", s())], &["run_id"]), &["id", "state", "cycle"]),
        wr("t3pt_run_create", "Create and optionally auto-start a run", true, false, true, schema_obj(vec![("project_id", s()), ("name", s()), ("max_cycles", i()), ("auto_start", b()), ("config", obj())], &["project_id", "name"]), &["run", "launched"]),
        wr("t3pt_start_run", "Create and immediately start a verification run", true, false, true, schema_obj(vec![("project_id", s()), ("name", s()), ("max_cycles", i()), ("config", obj())], &["project_id", "name"]), &["run", "launched"]),
        wr("t3pt_run_start", "Start an existing draft run", false, false, true, schema_obj(vec![("run_id", s())], &["run_id"]), &["ok", "run_id", "started"]),
        wr("t3pt_run_pause", "Pause an active run", true, false, false, schema_obj(vec![("run_id", s())], &["run_id"]), &["ok", "state"]),
        wr("t3pt_run_resume", "Resume a paused run", true, false, false, schema_obj(vec![("run_id", s())], &["run_id"]), &["ok", "state"]),
        wr("t3pt_run_stop", "Stop an active run cleanly", true, true, false, schema_obj(vec![("run_id", s())], &["run_id"]), &["ok", "state"]),
        wr("t3pt_run_kill_all", "Emergency stop all active runs", true, true, false, schema_obj(vec![], &[]), &["ok", "stopped_count", "stopped_runs"]),
        wr("t3pt_run_state", "Transition run state directly", false, false, false, schema_obj(vec![("run_id", s()), ("state", s()), ("cycle", i())], &["run_id", "state"]), &["ok", "state"]),
        wr("t3pt_run_steer", "Inject a live steering instruction into running agents mid-run", true, false, false, schema_obj(vec![("run_id", s()), ("message", s()), ("role", s()), ("surface_id", s()), ("issued_by", s())], &["run_id", "message"]), &["ok", "run_id", "seq"]),
        ro("t3pt_next_task", "Inspect queued, active, and completed tasks for a run", true, schema_obj(vec![("run_id", s())], &["run_id"]), &["tasks"]),
        ro("t3pt_observe", "Read captured observations for a run (optionally filtered by surface_id)", true, schema_obj(vec![("run_id", s()), ("surface_id", s()), ("limit", i())], &["run_id"]), &["observations"]),
        ro("t3pt_run_findings", "List findings produced during one run", true, schema_obj(vec![("run_id", s())], &["run_id"]), &["findings"]),
        ro("t3pt_run_events", "Read sequential blackboard events for a run", true, schema_obj(vec![("run_id", s()), ("since_seq", i()), ("limit", i())], &["run_id"]), &["events"]),
        ro("t3pt_gate", "Inspect release gate verdict and live scoring metrics for a run", true, schema_obj(vec![("run_id", s())], &["run_id"]), &["run_id", "latest_gate", "metrics"]),
        ro("t3pt_report", "Generate run report (json | md | html | sarif | junit)", true, schema_obj(vec![("run_id", s()), ("format", s())], &["run_id"]), &["format", "report", "text"]),
        ro("t3pt_run_report", "Alias for t3pt_report (json | md | html | sarif | junit)", false, schema_obj(vec![("run_id", s()), ("format", s())], &["run_id"]), &["format", "report", "text"]),
        ro("t3pt_artefact_get", "Fetch a stored artefact by SHA-512 hex digest", false, schema_obj(vec![("sha", s())], &["sha"]), &["sha", "content"]),

        // ---- Documents / Claims / Findings ----
        ro("t3pt_documents", "List ingested specification documents for a project", false, schema_obj(vec![("project_id", s())], &["project_id"]), &["documents"]),
        ro("t3pt_document_spans", "List parsed heading and paragraph spans of a document", false, schema_obj(vec![("document_id", s())], &["document_id"]), &["spans"]),
        wr("t3pt_ingest_doc", "Ingest a markdown specification document; the Archivist writes its claims in the next cycle of a run", true, false, false, schema_obj(vec![("project_id", s()), ("title", s()), ("doc_type", s()), ("body", s()), ("source_uri", s()), ("extract_claims", b())], &["project_id", "title", "body"]), &["id", "sha512", "span_count", "claims_extracted"]),
        ro("t3pt_findings", "List findings for a project with optional status, surface, run_id, and severity filters", true, schema_obj(vec![("project_id", s()), ("status", s()), ("surface_id", s()), ("run_id", s()), ("severity", s())], &["project_id"]), &["findings"]),
        ro("t3pt_finding", "Get full details and repro steps for one finding", true, schema_obj(vec![("id", s())], &["id"]), &["id", "title", "severity", "status"]),
        wr("t3pt_submit_finding", "Update finding triage status or severity", true, false, false, schema_obj(vec![("id", s()), ("status", s()), ("severity", s()), ("note", s())], &["id"]), &["id", "status", "severity"]),
        wr("t3pt_finding_set", "Alias for t3pt_submit_finding", false, false, false, schema_obj(vec![("id", s()), ("status", s()), ("severity", s()), ("note", s())], &["id"]), &["id", "status", "severity"]),
        wr("t3pt_finding_report", "Record a bug the moment it is seen, as it was seen; causes and fixes follow as notes", true, false, false, schema_obj(vec![("project_id", s()), ("title", s()), ("description", s()), ("severity", s()), ("repro", arr_s())], &["project_id", "title", "description"]), &["id", "deduplicated"]),
        wr("t3pt_finding_note", "Add a cause, a fix or a release to a finding's history", true, false, false, schema_obj(vec![("id", s()), ("note", s())], &["id", "note"]), &["ok", "id"]),
        wr("t3pt_finding_waive", "Waive a finding with an operator reason", true, false, false, schema_obj(vec![("id", s()), ("reason", s()), ("waived_by", s())], &["id", "reason"]), &["ok", "finding"]),
        ro("t3pt_claims", "List project claims with optional verdict and surface filters", true, schema_obj(vec![("project_id", s()), ("verdict", s()), ("surface_id", s())], &["project_id"]), &["claims", "rollup"]),
        ro("t3pt_claim_get", "Get one claim and its verdict details", false, schema_obj(vec![("id", s())], &["id"]), &["id", "statement", "verdict"]),
        wr("t3pt_submit_verdict", "Record a claim verification verdict", false, false, false, schema_obj(vec![("id", s()), ("verdict", s()), ("reason", s()), ("covered_by", arr_s())], &["id", "verdict"]), &["ok", "claim"]),
        wr("t3pt_claim_verdict", "Alias for t3pt_submit_verdict", false, false, false, schema_obj(vec![("id", s()), ("verdict", s()), ("reason", s()), ("covered_by", arr_s())], &["id", "verdict"]), &["ok", "claim"]),

        // ---- Inbox / Agents / Knowledge / Prompts ----
        ro("t3pt_inbox", "List operator inbox questions", true, schema_obj(vec![("project_id", s()), ("status", s())], &[]), &["items"]),
        wr("t3pt_inbox_ask", "Post an operator question into the inbox", false, false, false, schema_obj(vec![("project_id", s()), ("question", s()), ("run_id", s()), ("blocking", b()), ("options", arr_s())], &["project_id", "question"]), &["id"]),
        wr("t3pt_inbox_answer", "Answer an open operator inbox question", true, false, false, schema_obj(vec![("id", s()), ("answer", s())], &["id", "answer"]), &["ok", "item"]),
        ro("t3pt_agents", "List all agent roles, capabilities, tools, and active workers", false, schema_obj(vec![], &[]), &["roles", "registered"]),
        ro("t3pt_knowledge_list", "List active knowledge entries for a project", false, schema_obj(vec![("project_id", s())], &["project_id"]), &["entries"]),
        ro("t3pt_search", "Search the project knowledge base", true, schema_obj(vec![("project_id", s()), ("q", s()), ("limit", i())], &["project_id", "q"]), &["hits"]),
        wr("t3pt_knowledge_promote", "Promote a verified lesson into project knowledge", false, false, false, schema_obj(vec![("project_id", s()), ("title", s()), ("body", s()), ("tags", arr_s()), ("diff", s()), ("write_to_pack", b())], &["project_id", "title", "body"]), &["decision", "id"]),
        ro("t3pt_prompts", "List versioned agent prompts and eval reports", false, schema_obj(vec![("subject", s())], &[]), &["versions"]),
        ro("t3pt_prompts_active", "Get currently active prompt bodies by role subject", false, schema_obj(vec![], &[]), &["active"]),
        wr("t3pt_prompt_propose", "Propose a new versioned agent prompt (runs lint + eval)", false, false, false, schema_obj(vec![("subject", s()), ("body", s()), ("proposed_by", s())], &["subject", "body"]), &["id", "lint", "eval"]),
        wr("t3pt_prompt_approve", "Approve a proposed prompt version that passed lint and eval", false, false, false, schema_obj(vec![("id", s()), ("decided_by", s())], &["id"]), &["approved"]),
        wr("t3pt_prompt_reject", "Reject a proposed prompt version", false, false, false, schema_obj(vec![("id", s()), ("decided_by", s())], &["id"]), &["rejected"]),

        // ---- Compiled Tests / Eval / Interposer / Chat ----
        ro("t3pt_tests", "List compiled regression tests for a project", false, schema_obj(vec![("project_id", s())], &["project_id"]), &["tests"]),
        wr("t3pt_emit_test", "Register a compiled regression test", false, false, false, schema_obj(vec![("project_id", s()), ("name", s()), ("emitter", s()), ("repo_path", s()), ("rel_path", s()), ("claim_ids", arr_s()), ("journey_id", s())], &["project_id", "name"]), &["id"]),
        wr("t3pt_test_sabotage", "Run mutation/sabotage self-verification against a compiled test", false, false, false, schema_obj(vec![("id", s()), ("project_id", s()), ("source", s())], &["id", "project_id"]), &["passed"]),
        wr("t3pt_eval_bugzoo", "Run Bug Zoo calibration suite in clean or defective mode", false, false, false, schema_obj(vec![("mode", s())], &[]), &["mode", "findings"]),
        ro("t3pt_interposer_rules", "List active HTTP interposer header/routing rules", false, schema_obj(vec![], &[]), &["rules"]),
        wr("t3pt_interposer_rule_create", "Create an explicit non-wildcard HTTP interposer rule", false, false, false, schema_obj(vec![("host", s()), ("path_regex", s()), ("headers", obj()), ("persona", s())], &["host"]), &["rule"]),
        wr("t3pt_interposer_rule_delete", "Delete an HTTP interposer rule by ID", false, true, false, schema_obj(vec![("id", i())], &["id"]), &["ok"]),
        ro("t3pt_interposer_requests", "List captured HTTP interposer request logs", false, schema_obj(vec![("limit", i())], &[]), &["requests"]),
        ro("t3pt_chat_threads", "List operator chat threads", false, schema_obj(vec![("project_id", s())], &[]), &["threads"]),
        wr("t3pt_chat_thread_create", "Create an operator chat thread", false, false, false, schema_obj(vec![("project_id", s()), ("run_id", s()), ("title", s())], &[]), &["thread"]),
        ro("t3pt_chat_messages", "List messages in an operator chat thread", false, schema_obj(vec![("thread_id", s())], &["thread_id"]), &["messages"]),
        wr("t3pt_chat_send", "Post a message or slash command to an operator chat thread (and steer active run)", true, false, false, schema_obj(vec![("thread_id", s()), ("body", s()), ("role_target", s()), ("project_id", s()), ("run_id", s())], &["thread_id", "body"]), &["user_message", "assistant_message"]),

        // ---- Cloud Sync + Sandboxed CodeMode ----
        ro("t3pt_sync_status", "Whether encrypted sync is connected, and how much of a project the cloud holds", true, schema_obj(vec![("project_id", s())], &[]), &["cloud_url", "vault_master_key", "cloud_token", "cloud_project_id", "cloud_items", "cloud_error"]),
        wr("t3pt_sync_push", "Strip addresses and secrets from findings and lessons, encrypt them here, and store them in the project's cloud copy", true, false, true, schema_obj(vec![("project_id", s()), ("cloud_project_id", s()), ("stack_tag", s())], &["project_id"]), &["pushed", "unchanged", "skipped_invalid"]),
        wr("t3pt_sync_pull", "Decrypt the project's cloud copy here and add what is new to its lessons", true, false, true, schema_obj(vec![("project_id", s()), ("cloud_project_id", s()), ("stack_tag", s()), ("limit", i())], &["project_id"]), &["imported", "skipped_duplicate", "unreadable", "titles"]),
        wr("t3pt_sync_delete", "Delete items of one project from its cloud copy: filter kind project, item (id), stack (stack_tag) or date_range (from, to)", false, true, true, schema_obj(vec![("project_id", s()), ("filter", obj())], &["project_id", "filter"]), &["deleted"]),
        wr("t3pt_code", "Execute a bounded CodeMode script against typed t3pt.* SDK helpers in a sandbox", true, false, false, schema_obj(vec![("script", s()), ("params", obj())], &["script"]), &["ok", "result", "steps"]),
    ]
}

pub fn mcp_tool_specs_json(profile: McpProfile) -> Vec<Value> {
    mcp_catalog()
        .into_iter()
        .filter(|t| matches!(profile, McpProfile::Full) || t.operator_profile)
        .map(|t| t.to_mcp_json())
        .collect()
}

pub fn find_mcp_tool(name: &str) -> Option<McpToolDef> {
    mcp_catalog().into_iter().find(|t| t.name == name)
}

pub fn is_mutating_mcp_tool(name: &str) -> bool {
    find_mcp_tool(name).map(|t| !t.read_only).unwrap_or(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp_routes::mcp_route_for_tool;

    /// The smallest arguments that satisfy a tool's declared `required` list, so the
    /// route check exercises the mapping rather than argument validation.
    fn minimal_args(schema: &serde_json::Value) -> serde_json::Value {
        let mut out = serde_json::Map::new();
        let props = schema.get("properties").and_then(|p| p.as_object());
        for key in schema
            .get("required")
            .and_then(|r| r.as_array())
            .into_iter()
            .flatten()
            .filter_map(|k| k.as_str())
        {
            let ty = props
                .and_then(|p| p.get(key))
                .and_then(|d| d.get("type"))
                .and_then(|t| t.as_str())
                .unwrap_or("string");
            let v = match ty {
                "integer" | "number" => json!(1),
                "boolean" => json!(true),
                "object" => json!({}),
                "array" => json!([]),
                _ => json!("x"),
            };
            out.insert(key.to_string(), v);
        }
        serde_json::Value::Object(out)
    }

    #[test]
    fn every_catalog_tool_has_matching_route_and_annotations() {
        let catalog = mcp_catalog();
        assert!(catalog.len() >= 80, "expected full API parity catalog");
        for t in &catalog {
            let args = minimal_args(&t.input_schema);
            // Tool-specific argument rules (one-of fields and the like) may still refuse the
            // minimal arguments; only "unknown tool" means the mapping itself is missing.
            if let Err(e) = mcp_route_for_tool(t.name, &args) {
                assert_ne!(e.message, "unknown tool", "missing route mapping for {}", t.name);
            }
            let spec = t.to_mcp_json();
            assert!(spec["annotations"]["readOnlyHint"].is_boolean());
            assert!(spec["outputSchema"]["type"] == "object");
        }
        let raw = serde_json::to_string(&mcp_tool_specs_json(McpProfile::Full)).unwrap();
        assert!(!raw.contains("PQC"));
    }

    #[test]
    fn operator_profile_is_focused_and_includes_key_workflows() {
        let op = mcp_tool_specs_json(McpProfile::Operator);
        let full = mcp_tool_specs_json(McpProfile::Full);
        assert!(op.len() < full.len());
        let names: Vec<&str> = op
            .iter()
            .filter_map(|v| v.get("name").and_then(|s| s.as_str()))
            .collect();
        for req in [
            "t3pt_latest_surface_summary",
            "t3pt_run_steer",
            "t3pt_start_run",
            "t3pt_findings",
            "t3pt_code",
            "t3pt_sync_push",
            "t3pt_sync_pull",
        ] {
            assert!(names.contains(&req), "operator profile missing {req}");
        }
        let hostile = mcp_route_for_tool(
            "t3pt_act",
            &json!({"journey_id": "j1", "action_class": "hostile"}),
        );
        assert!(hostile.is_err());
    }
}
