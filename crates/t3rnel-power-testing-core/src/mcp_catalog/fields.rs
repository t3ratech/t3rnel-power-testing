//! Fields that several MCP tools share.

use super::schema::{list, nested, opt, req, Field};
use serde_json::json;

pub(super) const FINDING_STATUS: &[&str] = &[
    "candidate", "reproduced", "confirmed", "rejected", "flaky", "fixed", "waived", "duplicate",
];
pub(super) const SEVERITY: &[&str] = &["low", "medium", "high", "critical"];
pub(super) const VERDICT: &[&str] = &["verified", "violated", "untestable", "not_yet_tested"];
pub(super) const ENVIRONMENT: &[&str] = &["local", "staging", "production"];
pub(super) const DRIVER: &[&str] = &["t3rnel", "playwright-mcp", "cdp", "flutter-web"];

pub(super) fn project_id() -> Field {
    req("project_id", "string", "ID of the project (UUID), from t3pt_project_list")
}

pub(super) fn run_id() -> Field {
    req("run_id", "string", "ID of the run (UUID), from t3pt_run_list or t3pt_run_launch")
}

pub(super) fn finding_id() -> Field {
    req("id", "string", "ID of the finding (UUID), from t3pt_finding_list")
}

pub(super) fn surface_filter() -> Field {
    opt("surface_id", "string", "Only this surface: its ID, its name or its kind, for example web.consumer")
}

pub(super) fn max_cycles() -> Field {
    opt("max_cycles", "integer", "Most test cycles the run may take before it stops by itself")
        .range(1, 1000)
        .default(json!(12))
}

pub(super) fn ok() -> Field {
    req("ok", "boolean", "True when the change was made")
}

pub(super) fn project() -> Vec<Field> {
    vec![
        req("id", "string", "Project ID, used as project_id by the other tools"),
        req("name", "string", "Project name"),
        opt("description", "string?", "What the project tests"),
        opt("config", "object", "Project settings: allowed and denied addresses, browser, gate limits"),
        opt("env_tags", "[string]", "Environments the project covers"),
        opt("baseline_run_id", "string?", "Run that later runs are compared with, or null"),
        opt("created_at", "string", "Creation time, ISO 8601"),
        opt("updated_at", "string", "Last change, ISO 8601"),
    ]
}

pub(super) fn surface() -> Vec<Field> {
    vec![
        req("id", "string", "Surface ID"),
        req("name", "string", "Surface name"),
        req("kind", "string", "Kind, for example web.consumer or api.rest"),
        opt("base", "string?", "Address the agents open, for web and API surfaces"),
        opt("package", "string?", "Android package name or iOS bundle ID, for mobile surfaces"),
        opt("driver", "string?", "Browser driver chosen for this surface, or null for the project's"),
        opt("env", "string", "Environment: local, staging or production"),
        opt("proxy", "boolean", "True when its traffic goes through the recording proxy"),
    ]
}

pub(super) fn run() -> Vec<Field> {
    vec![
        req("id", "string", "Run ID, used as run_id by the other tools"),
        opt("project_id", "string", "Project the run belongs to"),
        opt("name", "string", "Run name"),
        req("state", "string", "draft, preflight, mapping, running, saturating, gated, paused, stopped or failed"),
        opt("cycle", "integer", "Cycle the run is in"),
        opt("max_cycles", "integer", "Cycle at which the run stops by itself"),
        opt("is_baseline", "boolean", "True when later runs are compared with this one"),
        opt("started_at", "string?", "Start time, ISO 8601, or null"),
        opt("ended_at", "string?", "End time, ISO 8601, or null while it is active"),
    ]
}

pub(super) fn finding() -> Vec<Field> {
    vec![
        req("id", "string", "Finding ID"),
        req("title", "string", "What is wrong, in one line"),
        opt("description", "string", "What was seen, with its later history"),
        req("severity", "string", "low, medium, high or critical"),
        req("status", "string", "candidate, reproduced, confirmed, rejected, flaky, fixed, waived or duplicate"),
        opt("source", "string", "Agent role or person that reported it"),
        opt("surface", "string?", "Surface ID it was seen on, or null"),
        opt("run_id", "string", "Run that found it"),
        opt("repro", "[string]", "Steps that show it again"),
        opt("evidence", "array", "Stored screenshots, logs and traces"),
        opt("claim_ids", "[string]", "Claims it breaks"),
        opt("created_at", "string", "First seen, ISO 8601"),
        opt("updated_at", "string", "Last change, ISO 8601"),
    ]
}

pub(super) fn claim() -> Vec<Field> {
    vec![
        req("id", "string", "Claim ID"),
        req("text", "string", "The statement, as the specification makes it"),
        req("verdict", "string", "verified, violated, untestable or not_yet_tested"),
        opt("verdict_reason", "string?", "Why it has this verdict, or null"),
        opt("module", "string?", "Part of the product it is about, or null"),
        opt("stale", "boolean", "True when its document changed after the verdict"),
        opt("covered_by", "[string]", "Journeys and tests that prove it"),
        opt("source", "object", "Document, span and quote it comes from"),
    ]
}

pub(super) fn inbox_item() -> Vec<Field> {
    vec![
        req("id", "string", "Question ID, needed to answer it"),
        opt("project_id", "string", "Project that asks"),
        opt("run_id", "string?", "Run that asks, or null"),
        req("question", "string", "What the agents need to know"),
        opt("options", "array", "Suggested answers, if any"),
        opt("blocking", "boolean", "True when work waits for the answer"),
        req("status", "string", "open or answered"),
        opt("answer", "string?", "The answer, or null while it is open"),
    ]
}

pub(super) fn metrics() -> Vec<Field> {
    vec![
        opt("claims_total", "integer", "Claims in the project"),
        opt("claims_verified", "integer", "Claims proven"),
        opt("claims_violated", "integer", "Claims the product breaks"),
        opt("claims_untestable", "integer", "Claims that could not be tested"),
        opt("claims_not_tested", "integer", "Claims no test has reached"),
        opt("verified_ratio", "number", "Share of claims proven, 0 to 1"),
        opt("check_pass_rate", "number", "Share of checks that passed, 0 to 1"),
        opt("findings_critical", "integer", "Open critical findings"),
        opt("findings_high", "integer", "Open high findings"),
        opt("findings_medium", "integer", "Open medium findings"),
        opt("findings_low", "integer", "Open low findings"),
    ]
}

pub(super) fn drivers() -> Field {
    list("drivers", "Browser and device drivers on this computer", vec![
        req("name", "string", "Driver name"),
        req("available", "boolean", "True when it can be used now"),
        opt("detail", "string", "Where it was found, or what is missing"),
    ])
}

pub(super) fn launched_run() -> Vec<Field> {
    vec![
        nested("run", "The new run", run()).required(),
        req("launched", "boolean", "True when agents have started on it"),
    ]
}
