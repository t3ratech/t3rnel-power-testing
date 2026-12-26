//! Compiled tests, sabotage verification, Bug Zoo evaluation, and interposer control endpoints.

use crate::state::{ApiError, ApiState};
use axum::{
    extract::{Path, Query, State},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use t3rnel_power_testing_bugzoo as bugzoo;
use t3rnel_power_testing_codegen as codegen;
use t3rnel_power_testing_core::*;
use t3rnel_power_testing_gateway::{normalize_target_host, validate_resolved_target};
use t3rnel_power_testing_store::{self as store};
use utoipa::ToSchema;

#[derive(Deserialize)]
pub struct TestsQuery {
    pub project_id: String,
}

#[derive(Deserialize)]
pub struct CreateTest {
    pub project_id: String,
    pub name: String,
    #[serde(default = "default_emitter")]
    pub emitter: String,
    #[serde(default)]
    pub repo_path: String,
    #[serde(default)]
    pub rel_path: String,
    #[serde(default)]
    pub claim_ids: Vec<ClaimId>,
    #[serde(default)]
    pub journey_id: Option<JourneyId>,
}

fn default_emitter() -> String {
    "playwright".into()
}

#[utoipa::path(
    get,
    path = "/api/v1/tests",
    tag = "tests",
    responses((status = 200, description = "Compiled tests"))
)]
pub async fn list_tests(
    State(s): State<ApiState>,
    Query(q): Query<TestsQuery>,
) -> Result<Json<Value>, ApiError> {
    let pid = ProjectId::parse(&q.project_id).map_err(|_| ApiError::bad("bad project id"))?;
    let rows = store::misc::tests_for_project(&s.store, pid).await?;
    Ok(Json(json!({ "tests": rows })))
}

#[utoipa::path(
    post,
    path = "/api/v1/tests",
    tag = "tests",
    request_body = Value,
    responses((status = 200, description = "Compiled test registered"))
)]
pub async fn create_test(
    State(s): State<ApiState>,
    Json(b): Json<CreateTest>,
) -> Result<Json<Value>, ApiError> {
    let pid = ProjectId::parse(&b.project_id).map_err(|_| ApiError::bad("bad project id"))?;
    let emitter = EmitterKind::parse(&b.emitter).ok_or_else(|| ApiError::bad("bad emitter"))?;
    if !b.rel_path.trim().is_empty() {
        codegen::worktree::validate_test_path(std::path::Path::new(b.rel_path.trim()))
            .map_err(|e| ApiError::bad(e.to_string()))?;
    }
    let t = store::misc::CompiledTest {
        project_id: pid,
        name: b.name,
        emitter,
        repo_path: b.repo_path,
        rel_path: b.rel_path,
        claim_ids: b.claim_ids,
        journey_id: b.journey_id,
        sabotage_passed: false,
    };
    let id = store::misc::insert_test(&s.store, &t).await?;
    Ok(Json(json!({ "id": id })))
}

#[derive(Deserialize, ToSchema)]
pub struct SabotageBody {
    pub project_id: String,
    #[serde(default)]
    pub source: Option<String>,
}

#[utoipa::path(
    post,
    path = "/api/v1/tests/{id}/sabotage",
    tag = "tests",
    params(("id" = String, Path, description = "Test ID")),
    request_body = SabotageBody,
    responses((status = 200, description = "Sabotage verification report"))
)]
pub async fn sabotage_test(
    State(s): State<ApiState>,
    Path(id): Path<String>,
    Json(b): Json<SabotageBody>,
) -> Result<Json<Value>, ApiError> {
    let tid = TestId::parse(&id).map_err(|_| ApiError::bad("bad test id"))?;
    let pid = ProjectId::parse(&b.project_id).map_err(|_| ApiError::bad("bad project id"))?;
    let row = store::misc::tests_for_project(&s.store, pid)
        .await?
        .into_iter()
        .find(|t| t.id == tid)
        .ok_or_else(|| ApiError::not_found("compiled test"))?;

    let source = resolve_sabotage_source(&s, &row, b.source).await?;
    let report = codegen::sabotage_verify_source(&row.name, &source);
    store::misc::mark_sabotage(&s.store, tid, report.passed).await?;
    Ok(Json(json!(report)))
}

async fn resolve_sabotage_source(
    s: &ApiState,
    row: &store::misc::TestRow,
    inline: Option<String>,
) -> Result<String, ApiError> {
    if let Some(src) = inline.filter(|v| !v.trim().is_empty()) {
        return Ok(src);
    }
    if !row.rel_path.trim().is_empty() && !row.repo_path.trim().is_empty() {
        let confined = codegen::worktree::resolve_confined_dest(
            std::path::Path::new(&row.repo_path),
            std::path::Path::new(&row.rel_path),
        )
        .map_err(|e| ApiError::bad(format!("unsafe test path: {e}")))?;
        if confined.exists() {
            return std::fs::read_to_string(&confined)
                .map_err(|e| ApiError::from(anyhow::anyhow!(e)));
        }
    }
    if let Some(jid) = row.journey_id {
        let j = store::misc::get_journey(&s.store, jid)
            .await?
            .ok_or_else(|| ApiError::not_found("linked journey"))?;
        let framework = EmitterKind::parse(&row.emitter).unwrap_or(EmitterKind::Playwright);
        let emitted = codegen::emit(&codegen::EmitInput {
            journey: j.clone(),
            trace: VerifiedTrace {
                journey_id: Some(j.id),
                run_id: RunId::new(),
                context_id: ContextId::new(),
                steps: vec![],
                observations: vec![],
                seq_range: (0, 0),
                verified: true,
                failure: None,
            },
            framework,
            repo_root: std::path::PathBuf::from("."),
            out_dir: std::path::PathBuf::from("tests"),
            base_url: "http://127.0.0.1:8080".into(),
        })?;
        if let Some(file) = emitted.into_iter().next() {
            return Ok(file.content);
        }
    }
    Err(ApiError::bad(
        "no source provided and test file path does not exist on disk",
    ))
}

#[derive(Deserialize, Default, ToSchema)]
pub struct EvalBugZooBody {
    #[serde(default = "default_bugzoo_mode")]
    pub mode: String,
}

fn default_bugzoo_mode() -> String {
    "defective".into()
}

#[utoipa::path(
    post,
    path = "/api/v1/eval/bugzoo",
    tag = "eval",
    request_body = EvalBugZooBody,
    responses((status = 200, description = "Bug Zoo calibration report"))
)]
pub async fn eval_bugzoo(body: Option<Json<EvalBugZooBody>>) -> Result<Json<Value>, ApiError> {
    let mode_str = body.map(|b| b.0.mode).unwrap_or_else(default_bugzoo_mode);
    let mode = if mode_str.eq_ignore_ascii_case("clean") {
        bugzoo::BugZooMode::Clean
    } else {
        bugzoo::BugZooMode::Defective
    };
    let report = bugzoo::evaluate_bugzoo(mode).await?;
    Ok(Json(json!(report)))
}

#[derive(Deserialize, ToSchema)]
pub struct CreateInterposerRule {
    pub host: String,
    #[serde(default)]
    pub path_regex: Option<String>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default)]
    pub persona: Option<String>,
}

#[derive(Deserialize)]
pub struct InterposerReqQuery {
    #[serde(default = "default_req_limit")]
    pub limit: i64,
}

fn default_req_limit() -> i64 {
    100
}

#[utoipa::path(
    get,
    path = "/api/v1/interposer/rules",
    tag = "interposer",
    responses((status = 200, description = "Interposer rules"))
)]
pub async fn list_interposer_rules(State(s): State<ApiState>) -> Result<Json<Value>, ApiError> {
    let rules = store::interposer::list_all_rules(&s.store).await?;
    Ok(Json(json!({ "rules": rules })))
}

#[utoipa::path(
    post,
    path = "/api/v1/interposer/rules",
    tag = "interposer",
    request_body = CreateInterposerRule,
    responses((status = 200, description = "Interposer rule added"))
)]
pub async fn create_interposer_rule(
    State(s): State<ApiState>,
    Json(b): Json<CreateInterposerRule>,
) -> Result<Json<Value>, ApiError> {
    let raw_host = b.host.trim();
    if raw_host.is_empty() || raw_host == "*" || raw_host.contains('*') {
        return Err(ApiError::bad("explicit non-wildcard host is required"));
    }
    let normalized_host = normalize_target_host(raw_host)
        .ok_or_else(|| ApiError::bad("invalid interposer rule host"))?;
    let probe_url = format!("https://{normalized_host}/");
    let cfg = s.config.read().await.clone();
    let check_env = if cfg.local_only {
        EnvironmentTag::Local
    } else {
        EnvironmentTag::Staging
    };
    validate_resolved_target(&probe_url, check_env, !cfg.local_only)
        .await
        .map_err(ApiError::bad)?;
    if let Some(ref pat) = b.path_regex {
        regex::Regex::new(pat).map_err(|e| ApiError::bad(format!("invalid path_regex: {e}")))?;
    }
    let row = store::interposer::add_rule(
        &s.store,
        &normalized_host,
        b.path_regex.as_deref(),
        &b.headers,
        b.persona.as_deref(),
    )
    .await?;
    Ok(Json(json!({ "rule": row })))
}

#[utoipa::path(
    delete,
    path = "/api/v1/interposer/rules/{id}",
    tag = "interposer",
    params(("id" = i64, Path, description = "Rule ID")),
    responses((status = 200, description = "Interposer rule deleted"))
)]
pub async fn delete_interposer_rule(
    State(s): State<ApiState>,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    store::interposer::delete_rule(&s.store, id).await?;
    Ok(Json(json!({ "ok": true })))
}

#[utoipa::path(
    get,
    path = "/api/v1/interposer/requests",
    tag = "interposer",
    responses((status = 200, description = "Interposer request log"))
)]
pub async fn list_interposer_requests(
    State(s): State<ApiState>,
    Query(q): Query<InterposerReqQuery>,
) -> Result<Json<Value>, ApiError> {
    let rows = store::interposer::list_requests(&s.store, q.limit.clamp(1, 500)).await?;
    Ok(Json(json!({ "requests": rows })))
}
