//! Internal REST v1 route dispatcher shared by hosted MCP and sandboxed CodeMode.

use crate::auth::Role;
use crate::state::{ApiError, ApiState};
use axum::{
    extract::{Path, Query, State},
    Json,
};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use std::collections::HashMap;

fn parse_query<T: DeserializeOwned>(raw_q: &str) -> Result<T, ApiError> {
    let mut map = serde_json::Map::new();
    for (k, v) in url::form_urlencoded::parse(raw_q.as_bytes()) {
        let val = if let Ok(n) = v.parse::<i64>() {
            Value::Number(n.into())
        } else if v == "true" {
            Value::Bool(true)
        } else if v == "false" {
            Value::Bool(false)
        } else {
            Value::String(v.into_owned())
        };
        map.insert(k.into_owned(), val);
    }
    serde_json::from_value(Value::Object(map)).map_err(|e| ApiError::bad(format!("bad query: {e}")))
}

fn parse_body<T: DeserializeOwned>(body: Option<Value>) -> Result<T, ApiError> {
    let val = body.unwrap_or_else(|| json!({}));
    serde_json::from_value(val).map_err(|e| ApiError::bad(format!("bad json body: {e}")))
}

fn decode_seg(s: &str) -> String {
    urlencoding::decode(s)
        .map(|c| c.into_owned())
        .unwrap_or_else(|_| s.to_string())
}

pub async fn dispatch_v1(
    s: &ApiState,
    role: Role,
    method: &str,
    path_and_query: &str,
    mut body: Option<Value>,
) -> Result<Value, ApiError> {
    let (raw_path, raw_q) = path_and_query.split_once('?').unwrap_or((path_and_query, ""));
    let norm_path = raw_path.strip_prefix("/api/v1").unwrap_or(raw_path);

    if method != "GET" && !role.can_mutate() && norm_path != "/codemode/exec" {
        return Err(ApiError::forbidden(
            "viewer token cannot perform mutating actions",
        ));
    }

    let segs: Vec<String> = norm_path
        .trim_matches('/')
        .split('/')
        .filter(|p| !p.is_empty())
        .map(decode_seg)
        .collect();
    let refs: Vec<&str> = segs.iter().map(String::as_str).collect();
    let st = State(s.clone());

    let call = (method, refs.as_slice());
    if let ("POST", ["codemode", "exec"]) = call {
        return Ok(crate::codemode::exec_codemode_with_role(s, role, parse_body(body.take())?).await?.0);
    }
    if let Some(v) = system(st.clone(), call, raw_q, &mut body).await? {
        return Ok(v);
    }
    if let Some(v) = setup(st.clone(), call, raw_q, &mut body).await? {
        return Ok(v);
    }
    if let Some(v) = runs(st.clone(), call, raw_q, &mut body).await? {
        return Ok(v);
    }
    if let Some(v) = records(st.clone(), call, raw_q, &mut body).await? {
        return Ok(v);
    }
    if let Some(v) = prompts_tests(st.clone(), call, raw_q, &mut body).await? {
        return Ok(v);
    }
    Err(ApiError::not_found(&format!("{method} {raw_path}")))
}

/// Health, settings and the vault. `None` when the path belongs to another group.
async fn system(
    st: State<ApiState>,
    call: (&str, &[&str]),
    _raw_q: &str,
    body: &mut Option<Value>,
) -> Result<Option<Value>, ApiError> {
    let answer: Result<Value, ApiError> = match call {
        ("GET", ["health"]) => Ok(crate::system::health(st).await.0),
        ("GET", ["version"]) => Ok(crate::system::version(st).await.0),
        ("GET", ["system", "probes"]) => Ok(crate::system::system_probes(st).await?.0),
        ("GET", ["system", "doctor"]) => Ok(crate::system::system_doctor(st).await?.0),
        ("GET", ["vault"]) => Ok(crate::system::list_vault(st).await?.0),
        ("POST", ["vault"]) => Ok(crate::system::upsert_vault(st, Json(parse_body(body.take())?)).await?.0),
        ("DELETE", ["vault", name]) => {
            Ok(crate::system::delete_vault(st, Path((*name).into())).await?.0)
        }
        ("GET", ["settings"]) => Ok(crate::system::list_settings(st).await?.0),
        ("PUT", ["settings", key]) => {
            Ok(crate::system::put_setting(st, Path((*key).into()), Json(parse_body(body.take())?)).await?.0)
        }
        ("DELETE", ["settings", key]) => {
            Ok(crate::system::delete_setting(st, Path((*key).into())).await?.0)
        }

        _ => return Ok(None),
    };
    answer.map(Some)
}

/// Projects, surfaces, personas, journeys and schedules. `None` when the path belongs to another group.
async fn setup(
    st: State<ApiState>,
    call: (&str, &[&str]),
    raw_q: &str,
    body: &mut Option<Value>,
) -> Result<Option<Value>, ApiError> {
    let answer: Result<Value, ApiError> = match call {
        ("GET", ["projects"]) => Ok(crate::projects::list_projects(st).await?.0),
        ("POST", ["projects"]) => {
            Ok(crate::projects::create_project(st, Json(parse_body(body.take())?)).await?.0)
        }
        ("GET", ["projects", id]) => {
            Ok(crate::projects::get_project(st, Path((*id).into())).await?.0)
        }
        ("PATCH", ["projects", id]) => {
            Ok(crate::projects::update_project(st, Path((*id).into()), Json(parse_body(body.take())?)).await?.0)
        }
        ("POST", ["projects", id, "baseline"]) => {
            Ok(crate::projects::pin_baseline(st, Path((*id).into()), Json(parse_body(body.take())?)).await?.0)
        }
        ("POST", ["projects", pid, "scope", "verify"]) => {
            Ok(crate::projects::verify_project_scope(st, Path((*pid).into()), Json(parse_body(body.take())?)).await?.0)
        }
        ("GET", ["projects", pid, "ratings"]) => {
            let q = Query(parse_query::<crate::projects::RatingsQuery>(raw_q)?);
            Ok(crate::projects::project_ratings(st, Path((*pid).into()), q).await?.0)
        }

        ("GET", ["projects", pid, "surfaces"]) => {
            Ok(crate::surfaces::list_surfaces(st, Path((*pid).into())).await?.0)
        }
        ("POST", ["projects", pid, "surfaces"]) => {
            Ok(crate::surfaces::create_surface(st, Path((*pid).into()), Json(parse_body(body.take())?)).await?.0)
        }
        ("PATCH", ["projects", pid, "surfaces", sid]) => {
            Ok(crate::surfaces::update_surface(
                st,
                Path(((*pid).into(), (*sid).into())),
                Json(parse_body(body.take())?),
            )
            .await?
            .0)
        }
        ("GET", ["projects", pid, "surfaces", sid, "latest-summary"]) => {
            Ok(crate::surfaces::latest_surface_summary(
                st,
                Path(((*pid).into(), (*sid).into())),
            )
            .await?
            .0)
        }
        ("GET", ["projects", pid, "personas"]) => {
            Ok(crate::surfaces::list_personas(st, Path((*pid).into())).await?.0)
        }
        ("POST", ["projects", pid, "personas"]) => {
            Ok(crate::surfaces::create_persona(st, Path((*pid).into()), Json(parse_body(body.take())?)).await?.0)
        }
        ("GET", ["projects", pid, "journeys"]) => {
            Ok(crate::surfaces::list_journeys(st, Path((*pid).into())).await?.0)
        }
        ("POST", ["projects", pid, "journeys"]) => {
            Ok(crate::surfaces::create_journey(st, Path((*pid).into()), Json(parse_body(body.take())?)).await?.0)
        }
        ("POST", ["journeys", id, "run"]) => {
            let opt_b = body.take().map(|v| Json(serde_json::from_value(v).unwrap_or_default()));
            Ok(crate::surfaces::run_journey(st, Path((*id).into()), opt_b).await?.0)
        }

        ("GET", ["projects", pid, "schedules"]) => {
            Ok(crate::schedules::list_schedules(st, Path((*pid).into())).await?.0)
        }
        ("POST", ["projects", pid, "schedules"]) => {
            Ok(crate::schedules::create_schedule(st, Path((*pid).into()), Json(parse_body(body.take())?)).await?.0)
        }
        ("PATCH", ["schedules", id]) => {
            Ok(crate::schedules::update_schedule(st, Path((*id).into()), Json(parse_body(body.take())?)).await?.0)
        }
        ("DELETE", ["schedules", id]) => {
            Ok(crate::schedules::delete_schedule(st, Path((*id).into())).await?.0)
        }

        _ => return Ok(None),
    };
    answer.map(Some)
}

/// Runs, their events and evidence. `None` when the path belongs to another group.
async fn runs(
    st: State<ApiState>,
    call: (&str, &[&str]),
    raw_q: &str,
    body: &mut Option<Value>,
) -> Result<Option<Value>, ApiError> {
    let answer: Result<Value, ApiError> = match call {
        ("GET", ["runs"]) => Ok(crate::runs::list_recent_runs(st).await?.0),
        ("GET", ["projects", pid, "runs"]) => {
            Ok(crate::runs::list_runs(st, Path((*pid).into())).await?.0)
        }
        ("POST", ["projects", pid, "runs"]) => {
            Ok(crate::runs::create_run(st, Path((*pid).into()), Json(parse_body(body.take())?)).await?.0)
        }
        ("GET", ["runs", id]) => Ok(crate::runs::get_run(st, Path((*id).into())).await?.0),
        ("POST", ["runs", id, "state"]) => {
            Ok(crate::runs::set_run_state(st, Path((*id).into()), Json(parse_body(body.take())?)).await?.0)
        }
        ("POST", ["runs", id, "start"]) => Ok(crate::runs::start_run(st, Path((*id).into())).await?.0),
        ("POST", ["runs", id, "pause"]) => Ok(crate::runs::pause_run(st, Path((*id).into())).await?.0),
        ("POST", ["runs", id, "resume"]) => Ok(crate::runs::resume_run(st, Path((*id).into())).await?.0),
        ("POST", ["runs", id, "stop"]) => Ok(crate::runs::stop_run(st, Path((*id).into())).await?.0),
        ("POST", ["runs", id, "steer"]) => {
            Ok(crate::runs::steer_run(st, Path((*id).into()), Json(parse_body(body.take())?)).await?.0)
        }
        ("POST", ["kill"]) => Ok(crate::runs::kill_all_runs(st).await?.0),
        ("GET", ["runs", id, "events"]) => {
            let q = Query(parse_query::<crate::runs::EventQuery>(raw_q)?);
            Ok(crate::runs::run_events(st, Path((*id).into()), q).await?.0)
        }
        ("GET", ["runs", id, "tasks"]) => Ok(crate::runs::run_tasks(st, Path((*id).into())).await?.0),
        ("GET", ["runs", id, "findings"]) => {
            Ok(crate::runs::run_findings(st, Path((*id).into())).await?.0)
        }
        ("GET", ["runs", id, "observations"]) => {
            let q = Query(parse_query::<crate::runs::ObsQuery>(raw_q)?);
            Ok(crate::runs::run_observations(st, Path((*id).into()), q).await?.0)
        }
        ("GET", ["runs", id, "gate"]) => Ok(crate::runs::run_gate(st, Path((*id).into())).await?.0),
        ("GET", ["runs", id, "report"]) => {
            let q_vals: HashMap<String, String> = url::form_urlencoded::parse(raw_q.as_bytes())
                .into_owned()
                .collect();
            let fmt = q_vals.get("format").cloned().unwrap_or_else(|| "json".into());
            let q = crate::runs::ReportQuery { format: fmt.clone() };
            let resp = crate::runs::run_report(st, Path((*id).into()), Query(q)).await?;
            let bytes = axum::body::to_bytes(resp.into_body(), 8 * 1024 * 1024)
                .await
                .map_err(|e| ApiError::from(anyhow::anyhow!(e)))?;
            let text = String::from_utf8_lossy(&bytes).into_owned();
            if let Ok(parsed) = serde_json::from_str::<Value>(&text) {
                Ok(json!({ "format": fmt, "report": parsed }))
            } else {
                Ok(json!({ "format": fmt, "text": text }))
            }
        }
        ("GET", ["artefacts", sha]) => {
            let resp = crate::runs::get_artefact(st, Path((*sha).into())).await?;
            let bytes = axum::body::to_bytes(resp.into_body(), 8 * 1024 * 1024)
                .await
                .map_err(|e| ApiError::from(anyhow::anyhow!(e)))?;
            let text = String::from_utf8_lossy(&bytes).into_owned();
            Ok(json!({ "sha": sha, "content": text }))
        }

        _ => return Ok(None),
    };
    answer.map(Some)
}

/// Findings, claims, documents, the inbox and knowledge. `None` when the path belongs to another group.
async fn records(
    st: State<ApiState>,
    call: (&str, &[&str]),
    raw_q: &str,
    body: &mut Option<Value>,
) -> Result<Option<Value>, ApiError> {
    let answer: Result<Value, ApiError> = match call {
        ("GET", ["projects", pid, "documents"]) => {
            Ok(crate::governance::list_documents(st, Path((*pid).into())).await?.0)
        }
        ("GET", ["documents", id, "spans"]) => {
            Ok(crate::governance::list_document_spans(st, Path((*id).into())).await?.0)
        }
        ("POST", ["projects", pid, "documents"]) => {
            Ok(crate::governance::ingest_document(st, Path((*pid).into()), Json(parse_body(body.take())?)).await?.0)
        }
        ("GET", ["projects", pid, "claims"]) => {
            let q = Query(parse_query::<crate::governance::ListFilter>(raw_q)?);
            Ok(crate::governance::list_claims(st, Path((*pid).into()), q).await?.0)
        }
        ("GET", ["projects", pid, "findings"]) => {
            let q = Query(parse_query::<crate::governance::ListFilter>(raw_q)?);
            Ok(crate::governance::list_findings(st, Path((*pid).into()), q).await?.0)
        }
        ("GET", ["findings", id]) => {
            Ok(crate::governance::get_finding(st, Path((*id).into())).await?.0)
        }
        ("PATCH", ["findings", id]) => {
            Ok(crate::governance::update_finding(st, Path((*id).into()), Json(parse_body(body.take())?)).await?.0)
        }
        ("POST", ["projects", pid, "findings"]) => {
            Ok(crate::governance::report_finding(st, Path((*pid).into()), Json(parse_body(body.take())?)).await?.0)
        }
        ("POST", ["findings", id, "notes"]) => {
            Ok(crate::governance::note_finding(st, Path((*id).into()), Json(parse_body(body.take())?)).await?.0)
        }
        ("POST", ["findings", id, "waive"]) => {
            Ok(crate::governance::waive_finding(st, Path((*id).into()), Json(parse_body(body.take())?)).await?.0)
        }
        ("GET", ["claims", id]) => {
            Ok(crate::governance::get_claim(st, Path((*id).into())).await?.0)
        }
        ("PATCH", ["claims", id]) => {
            Ok(crate::governance::update_claim(st, Path((*id).into()), Json(parse_body(body.take())?)).await?.0)
        }
        ("GET", ["inbox"]) => {
            let q = Query(parse_query::<crate::governance::InboxQuery>(raw_q)?);
            Ok(crate::governance::list_inbox(st, q).await?.0)
        }
        ("POST", ["inbox"]) => {
            Ok(crate::governance::ask_inbox(st, Json(parse_body(body.take())?)).await?.0)
        }
        ("POST", ["inbox", id, "answer"]) => {
            Ok(crate::governance::answer_inbox(st, Path((*id).into()), Json(parse_body(body.take())?)).await?.0)
        }
        ("GET", ["agents"]) => Ok(crate::governance::list_agents(st).await?.0),
        ("GET", ["knowledge"]) => {
            let q = Query(parse_query::<crate::governance::KnowledgeListQuery>(raw_q)?);
            Ok(crate::governance::list_knowledge(st, q).await?.0)
        }
        ("GET", ["knowledge", "search"]) => {
            let q = Query(parse_query::<crate::governance::KnowledgeQuery>(raw_q)?);
            Ok(crate::governance::search_knowledge(st, q).await?.0)
        }
        ("POST", ["knowledge", "promote"]) => {
            Ok(crate::governance::promote_knowledge(st, Json(parse_body(body.take())?)).await?.0)
        }
        _ => return Ok(None),
    };
    answer.map(Some)
}

/// Prompts, tests, the interposer, chat and sync. `None` when the path belongs to another group.
async fn prompts_tests(
    st: State<ApiState>,
    call: (&str, &[&str]),
    raw_q: &str,
    body: &mut Option<Value>,
) -> Result<Option<Value>, ApiError> {
    let answer: Result<Value, ApiError> = match call {
        ("GET", ["prompts"]) => {
            let q = Query(parse_query::<crate::prompts::PromptListQuery>(raw_q)?);
            Ok(crate::prompts::list_prompt_versions(st, q).await?.0)
        }
        ("GET", ["prompts", "active"]) => Ok(crate::prompts::active_prompts(st).await?.0),
        ("POST", ["prompts", "proposals"]) => {
            Ok(crate::prompts::propose_prompt(st, Json(parse_body(body.take())?)).await?.0)
        }
        ("POST", ["prompts", id, "approve"]) => {
            Ok(crate::prompts::approve_prompt(st, Path((*id).into()), Json(parse_body(body.take())?)).await?.0)
        }
        ("POST", ["prompts", id, "reject"]) => {
            Ok(crate::prompts::reject_prompt(st, Path((*id).into()), Json(parse_body(body.take())?)).await?.0)
        }

        ("GET", ["tests"]) => {
            let q = Query(parse_query::<crate::tests_eval::TestsQuery>(raw_q)?);
            Ok(crate::tests_eval::list_tests(st, q).await?.0)
        }
        ("POST", ["tests"]) => {
            Ok(crate::tests_eval::create_test(st, Json(parse_body(body.take())?)).await?.0)
        }
        ("POST", ["tests", id, "sabotage"]) => {
            Ok(crate::tests_eval::sabotage_test(st, Path((*id).into()), Json(parse_body(body.take())?)).await?.0)
        }
        ("POST", ["eval", "bugzoo"]) => {
            let opt_b = body.take().map(|v| Json(serde_json::from_value(v).unwrap_or_default()));
            Ok(crate::tests_eval::eval_bugzoo(opt_b).await?.0)
        }
        ("GET", ["interposer", "rules"]) => {
            Ok(crate::tests_eval::list_interposer_rules(st).await?.0)
        }
        ("POST", ["interposer", "rules"]) => {
            Ok(crate::tests_eval::create_interposer_rule(st, Json(parse_body(body.take())?)).await?.0)
        }
        ("DELETE", ["interposer", "rules", id]) => {
            let num: i64 = id.parse().map_err(|_| ApiError::bad("bad rule id"))?;
            Ok(crate::tests_eval::delete_interposer_rule(st, Path(num)).await?.0)
        }
        ("GET", ["interposer", "requests"]) => {
            let q = Query(parse_query::<crate::tests_eval::InterposerReqQuery>(raw_q)?);
            Ok(crate::tests_eval::list_interposer_requests(st, q).await?.0)
        }
        ("GET", ["chat", "threads"]) => {
            let q = Query(parse_query::<crate::chat::ChatThreadQuery>(raw_q)?);
            Ok(crate::chat::list_chat_threads(st, q).await?.0)
        }
        ("POST", ["chat", "threads"]) => {
            Ok(crate::chat::create_chat_thread(st, Json(parse_body(body.take())?)).await?.0)
        }
        ("GET", ["chat", "threads", id, "messages"]) => {
            Ok(crate::chat::list_chat_messages(st, Path((*id).into())).await?.0)
        }
        ("POST", ["chat", "threads", id, "messages"]) => {
            Ok(crate::chat::post_chat_message(st, Path((*id).into()), Json(parse_body(body.take())?)).await?.0)
        }

        ("GET", ["sync", "status"]) => {
            let q = Query(parse_query::<crate::sync::SyncStatusQuery>(raw_q)?);
            Ok(crate::sync::sync_status(st, q).await?.0)
        }
        ("POST", ["sync", "push"]) => {
            Ok(crate::sync::sync_push(st, Json(parse_body(body.take())?)).await?.0)
        }
        ("POST", ["sync", "pull"]) => {
            Ok(crate::sync::sync_pull(st, Json(parse_body(body.take())?)).await?.0)
        }
        ("POST", ["sync", "delete"]) => {
            Ok(crate::sync::sync_delete(st, Json(parse_body(body.take())?)).await?.0)
        }
        _ => return Ok(None),
    };
    answer.map(Some)
}
