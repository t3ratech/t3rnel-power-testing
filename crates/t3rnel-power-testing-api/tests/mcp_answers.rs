//! Every tool that MCP clients see by default, called against a real Postgres: each answer must
//! match the output schema the tool publishes, because strict clients refuse one that does not.
//! Skipped when no test database URL is set.

use axum::{extract::{Query, State}, Extension, Json};
use serde_json::{json, Value};
use std::{collections::BTreeSet, sync::Arc};
use t3rnel_power_testing_api::{auth::Role, mcp::{mcp_http, McpHttpQuery}, ApiState};
use t3rnel_power_testing_bus::Bus;
use t3rnel_power_testing_core::{find_mcp_tool, mcp_tool_specs_json, McpProfile};
use t3rnel_power_testing_host::{ports::{InboxQuestion, OperatorInbox}, tier0::DbInbox};
use t3rnel_power_testing_store::Store;

struct Client {
    state: ApiState,
    called: BTreeSet<String>,
    faults: Vec<String>,
}

impl Client {
    async fn call(&mut self, name: &str, arguments: Value) -> Value {
        let request = json!({"id": 1, "method": "tools/call", "params": {"name": name, "arguments": arguments}});
        let answer = mcp_http(
            State(self.state.clone()),
            Some(Extension(Role::Operator)),
            Query(McpHttpQuery::default()),
            Json(serde_json::from_value(request).unwrap()),
        )
        .await
        .0;
        self.called.insert(name.to_string());
        let out = answer["result"]["structuredContent"].clone();
        if out.is_null() {
            self.faults.push(format!("{name} {arguments}: {}", answer["error"]));
            return out;
        }
        let schema = find_mcp_tool(name).unwrap().output_schema;
        for e in jsonschema::validator_for(&schema).unwrap().iter_errors(&out) {
            self.faults.push(format!("{name} {arguments}: {e} at {}", e.instance_path));
        }
        out
    }
}

fn id(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

#[tokio::test]
async fn every_default_tool_answers_as_its_schema_says() {
    let Ok(url) = std::env::var("T3PT_TEST_DATABASE_URL").or_else(|_| std::env::var("DATABASE_URL"))
    else {
        return;
    };
    let st = Store::connect(&url).await.unwrap();
    let inbox = Arc::new(DbInbox { store: st.clone() });
    let mut c = Client {
        state: ApiState::new(st.clone(), Bus::new(st), inbox.clone(), None),
        called: BTreeSet::new(),
        faults: vec![],
    };

    // The surface below is on this computer, which only a local-only server may open.
    c.state.config.write().await.local_only = true;
    c.call("t3pt_system_check", json!({})).await;
    let project = id(&c.call("t3pt_project_create", json!({"name": "mcp-answers"})).await["id"]);
    c.call("t3pt_project_list", json!({})).await;
    c.call("t3pt_surface_create", json!({"project_id": project, "name": "web", "base": "http://127.0.0.1:9"})).await;
    c.call("t3pt_surface_list", json!({"project_id": project})).await;
    c.call("t3pt_scope_verify", json!({"project_id": project, "target_url": "http://127.0.0.1:9", "mode": "attestation", "env": "local"})).await;
    c.call("t3pt_document_add", json!({"project_id": project, "title": "Spec", "body": "# Shop\n\nA paid order cannot be paid again.\n"})).await;
    let run = id(&c.call("t3pt_run_launch", json!({"project_id": project, "name": "first", "max_cycles": 1})).await["run"]["id"]);
    c.call("t3pt_run_list", json!({"project_id": project})).await;
    c.call("t3pt_run_list", json!({})).await;
    c.call("t3pt_run_get", json!({"run_id": run})).await;
    c.call("t3pt_run_steer", json!({"run_id": run, "message": "Test the refund page next"})).await;
    for action in ["pause", "resume", "stop"] {
        c.call("t3pt_run_control", json!({"run_id": run, "action": action})).await;
    }

    let finding = json!({"project_id": project, "title": "Order paid twice", "description": "The second payment is accepted.", "severity": "high", "repro": ["Pay", "Go back", "Pay again"]});
    let first = id(&c.call("t3pt_finding_report", finding.clone()).await["id"]);
    c.call("t3pt_finding_report", finding).await;
    c.call("t3pt_finding_get", json!({"id": first})).await;
    c.call("t3pt_finding_update", json!({"id": first, "note": "Seen in the browser too"})).await;
    c.call("t3pt_finding_list", json!({"project_id": project})).await;
    c.call("t3pt_finding_list", json!({"run_id": run})).await;
    c.call("t3pt_finding_waive", json!({"id": first, "reason": "Fixed in the next release", "waived_by": "Owner"})).await;
    c.call("t3pt_claim_list", json!({"project_id": project})).await;
    c.call("t3pt_gate_get", json!({"run_id": run})).await;
    for format in ["json", "md", "html", "sarif", "junit"] {
        c.call("t3pt_report_get", json!({"run_id": run, "format": format})).await;
    }

    // What the descriptions say about a repeated name, a repeated text and an unknown ID.
    let again = json!({"project_id": project, "name": "web", "base": "http://127.0.0.1:9"});
    c.call("t3pt_surface_create", again).await;
    let surfaces = c.call("t3pt_surface_list", json!({"project_id": project})).await;
    assert_eq!(surfaces["surfaces"].as_array().map(Vec::len), Some(2));
    let spec = json!({"project_id": project, "title": "Spec", "body": "# Shop\n\nAn order has one owner.\n"});
    let stored = c.call("t3pt_document_add", spec.clone()).await;
    assert_eq!(c.call("t3pt_document_add", spec).await["id"], stored["id"]);
    let unknown = uuid::Uuid::new_v4().to_string();
    assert!(c.faults.is_empty(), "{}", c.faults.join("\n"));
    c.call("t3pt_gate_get", json!({"run_id": unknown})).await;
    c.call("t3pt_finding_get", json!({"id": unknown})).await;
    assert_eq!(std::mem::take(&mut c.faults).len(), 2, "an unknown ID must be an error");

    let question: InboxQuestion = serde_json::from_value(json!({
        "id": t3rnel_power_testing_core::InboxId::new(), "project_id": project, "run_id": run,
        "question": "Which account may I use?", "options": ["The test account"], "blocking": true,
        "context_refs": [], "asked_at": "2026-01-01T00:00:00Z",
    }))
    .unwrap();
    inbox.ask(question).await.unwrap();
    let items = c.call("t3pt_inbox_list", json!({"project_id": project, "status": "open"})).await;
    c.call("t3pt_inbox_answer", json!({"id": items["items"][0]["id"], "answer": "The test account"})).await;

    let listed: BTreeSet<String> = mcp_tool_specs_json(McpProfile::Core).iter().map(|t| id(&t["name"])).collect();
    assert_eq!(listed.difference(&c.called).collect::<Vec<_>>(), Vec::<&String>::new(), "tools this test forgot");
    assert!(c.faults.is_empty(), "{}", c.faults.join("\n"));
}
