//! Agent-facing tool schema definitions mapped onto driver, gateway, and store operations.

use serde_json::{json, Value};
use t3rnel_power_testing_llm::ToolSpec;

pub mod names {
    pub const NAV: &str = "nav";
    pub const SNAPSHOT: &str = "snapshot";
    pub const CLICK: &str = "click";
    pub const FILL: &str = "fill";
    pub const TYPE: &str = "type";
    pub const SELECT: &str = "select";
    pub const PRESS: &str = "press";
    pub const SCROLL: &str = "scroll";
    pub const WAIT_FOR: &str = "wait_for";
    pub const SCREENSHOT: &str = "screenshot";
    pub const EVALUATE: &str = "evaluate";
    pub const OBSERVE: &str = "observe";
    pub const NOTE: &str = "note";
    pub const FINISH: &str = "finish";
    pub const VAULT_LOGIN: &str = "vault_login";
    pub const GET_OBSERVATION: &str = "get_observation";
    pub const GET_ARTEFACT: &str = "get_artefact";
    pub const GET_FINDING: &str = "get_finding";
    pub const EMIT_FINDING: &str = "emit_finding";
    pub const GET_CLAIMS: &str = "get_claims";
    pub const GET_SURFACE_MODEL: &str = "get_surface_model";
    pub const GET_PERSONAS: &str = "get_personas";
    pub const EMIT_JOURNEY: &str = "emit_journey";
    pub const GET_TRACE: &str = "get_trace";
    pub const GET_JOURNEY: &str = "get_journey";
    pub const EMIT_TEST_FILE: &str = "emit_test_file";
    pub const GET_RUN_SUMMARY: &str = "get_run_summary";
    pub const GET_FINDINGS: &str = "get_findings";
    pub const EMIT_REPORT: &str = "emit_report";
    pub const FETCH_URL: &str = "fetch_url";
    pub const RUN_SCANNER: &str = "run_scanner";
    pub const SEARCH_DOCS: &str = "search_docs";
    pub const EMIT_CLAIMS: &str = "emit_claims";
    pub const ASK_OPERATOR: &str = "ask_operator";
    pub const GET_CONTEXT: &str = "get_context";
    pub const REPLAY_FINDING: &str = "replay_finding";
    pub const EMIT_VERDICT: &str = "emit_verdict";
    pub const EMIT_CLAIM_VERDICT: &str = "emit_claim_verdict";
}

fn obj(props: Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": props,
        "required": required,
    })
}

fn s(desc: &str) -> Value {
    json!({"type": "string", "description": desc})
}

pub fn specs_for(names: &[&str]) -> Vec<ToolSpec> {
    names.iter().filter_map(|n| spec_for(n)).collect()
}

fn spec_for(name: &str) -> Option<ToolSpec> {
    let (description, parameters) =
        surface_tool(name).or_else(|| record_tool(name)).or_else(|| work_tool(name))?;
    Some(ToolSpec { name: name.to_string(), description: description.to_string(), parameters })
}

/// Tools that act on a page or a device.
fn surface_tool(name: &str) -> Option<(&'static str, Value)> {
    Some(match name {
        names::NAV => ("Navigate to a URL or Android package/activity.", obj(json!({"url": s("target URL or package")}), &["url"])),
        names::SNAPSHOT => ("Capture current page or device UI hierarchy and interactive elements.", obj(json!({}), &[])),
        names::CLICK => ("Click/tap an element by snapshot ref or visible text.", obj(json!({
            "ref": s("element ref like e12 or n3"),
            "text": s("visible text to click")
        }), &[])),
        names::FILL => ("Fill an input field by snapshot ref.", obj(json!({
            "ref": s("element ref"),
            "value": s("text to enter")
        }), &["ref", "value"])),
        names::TYPE => ("Type text into focused element or given ref.", obj(json!({
            "ref": s("optional element ref"),
            "text": s("text to type")
        }), &["text"])),
        names::SELECT => ("Select an option in a dropdown.", obj(json!({
            "ref": s("element ref"),
            "value": s("option value or label")
        }), &["ref", "value"])),
        names::PRESS => ("Press a keyboard or device key (Enter, Tab, Escape, Back, Home).", obj(json!({
            "key": s("key name")
        }), &["key"])),
        names::SCROLL => ("Scroll the viewport or screen.", obj(json!({
            "direction": {"type":"string","enum":["up","down","left","right"]},
            "amount": {"type":"integer","description":"pixels, default 600"}
        }), &["direction"])),
        names::WAIT_FOR => ("Wait until matching text/element appears or timeout.", obj(json!({
            "description": s("text or state to wait for"),
            "timeout_ms": {"type":"integer"}
        }), &["description"])),
        names::SCREENSHOT => ("Capture a PNG screenshot and store it as an artefact.", obj(json!({}), &[])),
        names::EVALUATE => ("Run JavaScript in the page.", obj(json!({
            "script": s("JS expression")
        }), &["script"])),
        names::OBSERVE => ("Record a formal state observation into the surface model.", obj(json!({
            "persona": s("optional active persona")
        }), &[])),
        names::NOTE => ("Append a structured agent note to the blackboard.", obj(json!({
            "text": s("note content")
        }), &["text"])),
        names::FINISH => ("Complete the current task with a structured summary.", obj(json!({
            "summary": s("concise result summary"),
            "data": {"type":"object","description":"structured result payload"},
            "goal_achieved": {"type":"boolean"}
        }), &["summary"])),
        names::VAULT_LOGIN => ("Sign in as a persona from a stored vault entry. First open the sign-in page and clear any consent wall or cookie banner; the engine then fills the form and submits it without showing you the credentials. The result says ok=true only when the page left the sign-in form; otherwise read `reason` and `page_message`, fix the step it names, and try again.", obj(json!({
            "entry": s("vault secret name, e.g. persona.customer")
        }), &["entry"])),
        _ => return None,
    })
}

/// Tools that read and write what is known: observations, findings, claims, journeys.
fn record_tool(name: &str) -> Option<(&'static str, Value)> {
    Some(match name {
        names::GET_OBSERVATION => ("Fetch a stored observation by id.", obj(json!({
            "id": s("observation id")
        }), &["id"])),
        names::GET_ARTEFACT => ("Fetch an artefact (screenshot, DOM dump) by sha512.", obj(json!({
            "sha512": s("artefact hash")
        }), &["sha512"])),
        names::GET_FINDING => ("Fetch a stored finding by id.", obj(json!({
            "id": s("finding id")
        }), &["id"])),
        names::EMIT_FINDING => ("Emit a defect in the target: something that differs from what it should do. A check that passes, or a test you could not run, is not a finding; record it with `note`. An address you guessed that answers 404 is not a finding either.", obj(json!({
            "title": s("short title naming the defect"),
            "description": s("defect detail"),
            "expected": s("what should happen, and the source: spec, claim, standard or convention"),
            "actual": s("what the target did instead, as observed"),
            "severity": {"type":"string","enum":["low","medium","high","critical"]},
            "repro": {"type":"array","items":{"type":"string"},"description":"the steps you took, in order, starting with the page, command or tool"},
            "surface_id": s("surface UUID; defaults to the task's surface"),
            "claim_ids": {"type":"array","items":{"type":"string"}}
        }), &["title", "description", "expected", "actual", "severity", "repro"])),
        names::GET_CLAIMS => ("List project claims, one page at a time: follow next_offset for more. Narrow by verdict or surface.", obj(json!({
            "verdict": s("verified|violated|untestable|not_yet_tested"),
            "surface_id": s("optional surface UUID"),
            "offset": {"type":"integer","description":"claims to skip"},
            "limit": {"type":"integer","description":"page size, default 40, at most 100"}
        }), &[])),
        names::GET_SURFACE_MODEL => ("Fetch surface configuration and states.", obj(json!({
            "surface_id": s("optional surface UUID")
        }), &[])),
        names::GET_PERSONAS => ("List configured test personas for this project.", obj(json!({}), &[])),
        names::EMIT_JOURNEY => ("Persist a composed multi-step journey.", obj(json!({
            "name": s("journey name"),
            "intent": s("what it verifies"),
            "steps": {"type":"array","items":{
                "type":"object",
                "properties": {
                    "kind": {"type":"string","enum":["ui","api","db_assert","log_assert","event_assert","mail_assert","wait","check","fork","cleanup"]},
                    "surface": s("ui: surface UUID from get_surface_model"),
                    "goal": s("ui: what to do and what must be visible afterwards"),
                    "persona": s("ui/api: persona name, if signed in"),
                    "method": s("api: HTTP method"),
                    "path": s("api: request path"),
                    "body": {"type":"object","description":"api: request body"}
                },
                "required": ["kind"]
            }},
            "claim_ids": {"type":"array","items":{"type":"string"}}
        }), &["name", "steps"])),
        names::GET_TRACE => ("Fetch recent blackboard trace events for this run.", obj(json!({}), &[])),
        names::GET_JOURNEY => ("Fetch a stored journey definition by id.", obj(json!({
            "id": s("journey id")
        }), &["id"])),
        _ => return None,
    })
}

/// Tools for tests, reports, requests, scanners and verdicts.
fn work_tool(name: &str) -> Option<(&'static str, Value)> {
    Some(match name {
        names::EMIT_TEST_FILE => ("Emit a permanent regression test file.", obj(json!({
            "path": s("repo-relative path"),
            "content": s("full file content"),
            "framework": {"type":"string","enum":["playwright","maestro","native-runner","k6","http"]},
            "claim_ids": {"type":"array","items":{"type":"string"}}
        }), &["path", "content", "framework"])),
        names::GET_RUN_SUMMARY => ("Fetch run status, findings count, and claim rollup.", obj(json!({}), &[])),
        names::GET_FINDINGS => ("List findings for the active run.", obj(json!({
            "status": s("candidate|reproduced|confirmed|rejected|flaky|fixed|waived")
        }), &[])),
        names::EMIT_REPORT => ("Emit a report markdown summary.", obj(json!({
            "title": s("report title"),
            "markdown": s("full markdown body")
        }), &["title", "markdown"])),
        names::FETCH_URL => ("Send an HTTP request with the HTTP harness (any method, headers, JSON or text body). Pass `persona` to keep that persona's cookies and the bearer token its login response returned; the token is replayed only to the issuing host and redacted from output. Credentials go in as vault placeholders, e.g. body {\"email\": \"{{vault:persona.customer/email}}\", \"password\": \"{{vault:persona.customer/password}}\"}. A long body is returned a page at a time (`more.next_offset`); a long OpenAPI document is listed as its operations.", obj(json!({
            "url": s("URL"),
            "offset": {"type": "integer", "description": "characters of the body to skip, to read the next page"},
            "method": s("HTTP method, default GET"),
            "headers": {"type": "object", "additionalProperties": {"type": "string"}},
            "body": {"description": "JSON value (sent as application/json) or a raw string"},
            "persona": s("persona name whose cookie jar and bearer token to use")
        }), &["url"])),
        names::RUN_SCANNER => ("Run an external security, TLS, accessibility, or performance scanner normalized via SARIF.", obj(json!({
            "scanner": s("scanner id e.g. trivy, semgrep, gitleaks, nuclei, testssl, shcheck, lighthouse, pa11y"),
            "target": s("target URL or repository path")
        }), &["scanner", "target"])),
        names::SEARCH_DOCS => ("Search ingested project knowledge and documents.", obj(json!({
            "query": s("search terms"),
            "limit": {"type":"integer"}
        }), &["query"])),
        names::EMIT_CLAIMS => ("Persist testable claims (scenarios). Ones already listed are skipped.", obj(json!({
            "claims": {"type":"array","items":{"type":"object","properties":{
                "text": s("one testable scenario: who does what, and the expected result"),
                "module": s("feature or page it belongs to"),
                "surface_id": s("surface UUID; defaults to the task surface"),
                "note": s("where it comes from"),
                "span_id": s("document tasks: the passage it comes from"),
                "quote": s("document tasks: the exact words of the passage")
            },"required":["text"]}}
        }), &["claims"])),
        names::ASK_OPERATOR => ("Ask the operator a question in the inbox.", obj(json!({
            "question": s("the question"),
            "options": {"type":"array","items":{"type":"string"}},
            "blocking": {"type":"boolean"}
        }), &["question"])),
        names::GET_CONTEXT => ("Fetch task context metadata.", obj(json!({
            "context_id": s("optional context UUID")
        }), &[])),
        names::REPLAY_FINDING => ("Inspect and prepare reproduction steps for a candidate finding.", obj(json!({
            "finding_id": s("finding id")
        }), &["finding_id"])),
        names::EMIT_VERDICT => ("Emit the Judge verdict for a finding.", obj(json!({
            "finding_id": s("finding id"),
            "reproduced": {"type":"boolean"},
            "inconclusive": {"type":"boolean","description":"true when the replay could not run (request failed, target unreachable, tool error). The finding stays a candidate for another replay; it is not rejected."},
            "confidence": {"type":"number"},
            "notes": s("evidence summary"),
            "flake_kind": s("pass|fail|timeout|order-dependent|data-dependent")
        }), &["finding_id", "reproduced", "notes"])),
        names::EMIT_CLAIM_VERDICT => ("Record a verification verdict for a claim.", obj(json!({
            "claim_id": s("claim UUID"),
            "verdict": {"type":"string","enum":["verified","violated","untestable","not_yet_tested"]},
            "reason": s("what you observed"),
            "evidence": {"type":"array","items":{"type":"string"},"description":"for `verified`: the `evidence` numbers of the calls that show the expected result, such as [\"E3\",\"E4\"]; for a change, the call that made it"},
            "covered_by": {"type":"array","items":{"type":"string"}}
        }), &["claim_id", "verdict", "reason"])),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The engine refuses a verdict without a reason, so the model has to be told it is needed.
    #[test]
    fn a_verdict_asks_for_its_reason() {
        let spec = spec_for(names::EMIT_CLAIM_VERDICT).unwrap();
        assert!(spec.parameters["required"].as_array().unwrap().contains(&json!("reason")));
    }
}
