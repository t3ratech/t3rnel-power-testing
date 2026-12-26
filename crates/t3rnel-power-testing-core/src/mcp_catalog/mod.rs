//! The MCP tool catalogue: names, descriptions, schemas and profiles.
//!
//! `core` is what a client sees unless it asks for more; `full` adds administration.

mod core_tools;
mod fields;
mod full_tools;
mod schema;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum McpProfile {
    #[default]
    Core,
    Full,
}

impl McpProfile {
    pub fn parse(raw: &str) -> Self {
        if raw.trim().eq_ignore_ascii_case("full") {
            Self::Full
        } else {
            Self::Core
        }
    }
}

#[derive(Debug, Clone)]
pub struct McpToolDef {
    pub name: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub core: bool,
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
            "title": self.title,
            "description": self.description,
            "inputSchema": self.input_schema,
            "outputSchema": self.output_schema,
            "annotations": {
                "title": self.title,
                "readOnlyHint": self.read_only,
                "destructiveHint": self.destructive,
                "idempotentHint": self.idempotent,
                "openWorldHint": self.open_world,
            }
        })
    }
}

/// Names used up to 0.1.3. They are not listed any more, but calling them still works.
const FORMER_NAMES: &[(&str, &str)] = &[
    ("t3pt_act", "t3pt_journey_run"),
    ("t3pt_agents", "t3pt_agent_list"),
    ("t3pt_chat_messages", "t3pt_chat_message_list"),
    ("t3pt_chat_send", "t3pt_chat_message_send"),
    ("t3pt_chat_threads", "t3pt_chat_thread_list"),
    ("t3pt_claim_verdict", "t3pt_claim_verdict_set"),
    ("t3pt_claims", "t3pt_claim_list"),
    ("t3pt_code", "t3pt_script_run"),
    ("t3pt_doctor", "t3pt_system_check"),
    ("t3pt_document_spans", "t3pt_document_span_list"),
    ("t3pt_documents", "t3pt_document_list"),
    ("t3pt_emit_test", "t3pt_test_register"),
    ("t3pt_eval_bugzoo", "t3pt_bugzoo_run"),
    ("t3pt_finding", "t3pt_finding_get"),
    ("t3pt_finding_set", "t3pt_finding_update"),
    ("t3pt_findings", "t3pt_finding_list"),
    ("t3pt_gate", "t3pt_gate_get"),
    ("t3pt_health", "t3pt_system_health"),
    ("t3pt_inbox", "t3pt_inbox_list"),
    ("t3pt_ingest_doc", "t3pt_document_add"),
    ("t3pt_interposer_requests", "t3pt_interposer_request_list"),
    ("t3pt_interposer_rules", "t3pt_interposer_rule_list"),
    ("t3pt_journeys", "t3pt_journey_list"),
    ("t3pt_knowledge_promote", "t3pt_knowledge_add"),
    ("t3pt_latest_surface_summary", "t3pt_surface_summary_get"),
    ("t3pt_next_task", "t3pt_run_task_list"),
    ("t3pt_observe", "t3pt_run_observation_list"),
    ("t3pt_personas", "t3pt_persona_list"),
    ("t3pt_probes", "t3pt_system_probes"),
    ("t3pt_project_pin_baseline", "t3pt_project_baseline_set"),
    ("t3pt_projects", "t3pt_project_list"),
    ("t3pt_prompts", "t3pt_prompt_list"),
    ("t3pt_prompts_active", "t3pt_prompt_active_get"),
    ("t3pt_ratings", "t3pt_rating_get"),
    ("t3pt_report", "t3pt_report_get"),
    ("t3pt_run_events", "t3pt_run_event_list"),
    ("t3pt_run_findings", "t3pt_finding_list"),
    ("t3pt_run_kill_all", "t3pt_run_stop_all"),
    ("t3pt_run_report", "t3pt_report_get"),
    ("t3pt_run_state", "t3pt_run_state_set"),
    ("t3pt_runs", "t3pt_run_list"),
    ("t3pt_runs_recent", "t3pt_run_list"),
    ("t3pt_schedule_toggle", "t3pt_schedule_set_enabled"),
    ("t3pt_schedules", "t3pt_schedule_list"),
    ("t3pt_search", "t3pt_knowledge_search"),
    ("t3pt_settings_delete", "t3pt_setting_reset"),
    ("t3pt_settings_list", "t3pt_setting_list"),
    ("t3pt_settings_set", "t3pt_setting_set"),
    ("t3pt_start_run", "t3pt_run_launch"),
    ("t3pt_submit_finding", "t3pt_finding_update"),
    ("t3pt_submit_verdict", "t3pt_claim_verdict_set"),
    ("t3pt_surfaces", "t3pt_surface_list"),
    ("t3pt_tests", "t3pt_test_list"),
    ("t3pt_vault_upsert", "t3pt_vault_set"),
    ("t3pt_version", "t3pt_system_version"),
];

/// The current name and arguments for a call that may use a former name.
pub(crate) fn current_call(name: &str, args: &Value) -> (String, Value) {
    if let Some(action) = match name {
        "t3pt_run_pause" => Some("pause"),
        "t3pt_run_resume" => Some("resume"),
        "t3pt_run_stop" => Some("stop"),
        _ => None,
    } {
        let mut args = args.clone();
        if let Some(map) = args.as_object_mut() {
            map.insert("action".into(), json!(action));
        }
        return ("t3pt_run_control".into(), args);
    }
    (current_name(name).to_string(), args.clone())
}

/// The current name of a tool; an unknown name comes back as it is.
pub fn current_name(name: &str) -> &str {
    match name {
        "t3pt_run_pause" | "t3pt_run_resume" | "t3pt_run_stop" => "t3pt_run_control",
        _ => FORMER_NAMES.iter().find(|(old, _)| *old == name).map_or(name, |(_, new)| new),
    }
}

pub fn mcp_catalog() -> Vec<McpToolDef> {
    let mut all = core_tools::tools();
    all.extend(full_tools::tools());
    all
}

pub fn mcp_tool_specs_json(profile: McpProfile) -> Vec<Value> {
    mcp_catalog()
        .into_iter()
        .filter(|t| t.core || profile == McpProfile::Full)
        .map(|t| t.to_mcp_json())
        .collect()
}

pub fn find_mcp_tool(name: &str) -> Option<McpToolDef> {
    let name = current_name(name);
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
    fn every_tool_and_every_former_name_has_a_route() {
        let catalog = mcp_catalog();
        let mut names: Vec<&str> = catalog.iter().map(|t| t.name).collect();
        names.extend(FORMER_NAMES.iter().map(|(old, _)| *old));
        names.extend(["t3pt_run_pause", "t3pt_run_resume", "t3pt_run_stop"]);
        for name in names {
            let tool = find_mcp_tool(name).unwrap_or_else(|| panic!("{name} leads to no tool"));
            let args = minimal_args(&tool.input_schema);
            // One-of rules may still refuse the smallest arguments; only "unknown tool" is a gap.
            if let Err(e) = mcp_route_for_tool(name, &args) {
                assert_ne!(e.message, "unknown tool", "no route for {name}");
            }
        }
    }

    /// Every field, however deep, says what it is.
    fn assert_described(tool: &str, path: &str, schema: &Value) {
        for (key, field) in schema["properties"].as_object().into_iter().flatten() {
            let text = field["description"].as_str().unwrap_or("");
            assert!(text.len() >= 8, "{tool}: {path}{key} has no description");
            assert_described(tool, &format!("{path}{key}."), field);
            assert_described(tool, &format!("{path}{key}[]."), &field["items"]);
        }
    }

    #[test]
    fn every_tool_explains_itself_its_input_and_its_output() {
        let catalog = mcp_catalog();
        let names: std::collections::HashSet<&str> = catalog.iter().map(|t| t.name).collect();
        assert_eq!(names.len(), catalog.len(), "two tools share a name");
        for t in &catalog {
            assert!((60..=600).contains(&t.description.len()), "{}: {} characters", t.name, t.description.len());
            assert!(!t.title.is_empty());
            assert_described(t.name, "input ", &t.input_schema);
            assert_described(t.name, "output ", &t.output_schema);
            assert!(t.output_schema["properties"].as_object().is_some_and(|p| !p.is_empty()), "{} returns nothing", t.name);
            assert!(!(t.read_only && t.destructive), "{}", t.name);
            for word in t.description.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')) {
                assert!(!word.starts_with("t3pt_") || names.contains(word), "{} points to {word}, which does not exist", t.name);
            }
        }
    }

    #[test]
    fn core_is_small_complete_and_the_default() {
        assert_eq!(McpProfile::parse(""), McpProfile::Core);
        assert_eq!(McpProfile::parse("operator"), McpProfile::Core);
        assert_eq!(McpProfile::parse("Full"), McpProfile::Full);
        let core: Vec<_> = mcp_catalog().into_iter().filter(|t| t.core).collect();
        assert!(core.len() <= 22, "{} tools are too many to choose from", core.len());
        let names: Vec<&str> = core.iter().map(|t| t.name).collect();
        for t in &core {
            assert!(t.description.len() >= 180, "{} says too little", t.name);
            for word in t.description.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')) {
                assert!(!word.starts_with("t3pt_") || names.contains(&word), "{} points to {word}, which core does not list", t.name);
            }
        }
        for step in ["project_create", "surface_create", "document_add", "run_launch", "run_control", "finding_list", "gate_get", "report_get"] {
            assert!(names.contains(&format!("t3pt_{step}").as_str()), "core lacks {step}");
        }
    }

    #[test]
    fn a_former_name_does_what_it_did() {
        let pause = mcp_route_for_tool("t3pt_run_pause", &json!({"run_id": "r1"})).unwrap();
        assert_eq!((pause.method, pause.path.as_str()), ("POST", "/api/v1/runs/r1/pause"));
        let recent = mcp_route_for_tool("t3pt_runs_recent", &json!({})).unwrap();
        assert_eq!(recent.path, "/api/v1/runs");
        let of_run = mcp_route_for_tool("t3pt_run_findings", &json!({"run_id": "r1"})).unwrap();
        assert_eq!(of_run.path, "/api/v1/runs/r1/findings");
        let hostile = mcp_route_for_tool("t3pt_act", &json!({"journey_id": "j1", "action_class": "hostile"}));
        assert_eq!(hostile.unwrap_err().code, -32001);
        assert!(is_mutating_mcp_tool("t3pt_run_stop") && !is_mutating_mcp_tool("t3pt_findings"));
    }
}
