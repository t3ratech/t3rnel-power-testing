//! Prompt versions: list, propose, approve and reject.

use crate::state::{ApiError, ApiState};
use axum::{
    extract::{Path, Query, State},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use t3rnel_power_testing_agent::{eval_prompt, lint_prompt};
use t3rnel_power_testing_core::*;
use t3rnel_power_testing_store::{self as store};
use utoipa::ToSchema;

#[derive(Deserialize)]
pub struct PromptListQuery {
    pub subject: Option<String>,
}

#[derive(Deserialize, ToSchema)]
pub struct ProposePrompt {
    pub subject: String,
    pub body: String,
    #[serde(default)]
    pub proposed_by: Option<String>,
}

#[derive(Deserialize, ToSchema)]
pub struct DecidePrompt {
    #[serde(default)]
    pub decided_by: Option<String>,
}

#[utoipa::path(
    get,
    path = "/api/v1/prompts",
    tag = "prompts",
    responses((status = 200, description = "Prompt version history"))
)]
pub async fn list_prompt_versions(
    State(s): State<ApiState>,
    Query(q): Query<PromptListQuery>,
) -> Result<Json<Value>, ApiError> {
    let rows = store::prompts::list(&s.store, q.subject.as_deref()).await?;
    Ok(Json(json!({ "versions": rows })))
}

#[utoipa::path(
    get,
    path = "/api/v1/prompts/active",
    tag = "prompts",
    responses((status = 200, description = "Active prompt bodies"))
)]
pub async fn active_prompts(State(s): State<ApiState>) -> Result<Json<Value>, ApiError> {
    let bodies = store::prompts::active_bodies(&s.store).await?;
    let map: serde_json::Map<String, Value> = bodies
        .into_iter()
        .map(|(k, v)| (k, Value::String(v)))
        .collect();
    Ok(Json(json!({ "active": Value::Object(map) })))
}

#[utoipa::path(
    post,
    path = "/api/v1/prompts/proposals",
    tag = "prompts",
    request_body = ProposePrompt,
    responses((status = 200, description = "Prompt proposal recorded"))
)]
pub async fn propose_prompt(
    State(s): State<ApiState>,
    Json(b): Json<ProposePrompt>,
) -> Result<Json<Value>, ApiError> {
    let subject = b.subject.trim();
    let valid =
        subject == store::prompts::SUBJECT_CONSTITUTION || AgentRole::parse(subject).is_some();
    if !valid {
        return Err(ApiError::bad(
            "subject must be 'constitution' or a valid role slug",
        ));
    }
    let lint = lint_prompt(subject, &b.body);
    let eval = eval_prompt(subject, &b.body);
    let p = store::prompts::NewPromptVersion {
        subject: subject.to_string(),
        body: b.body,
        lint_report: serde_json::to_value(&lint)?,
        eval_report: serde_json::to_value(&eval)?,
        proposed_by: b.proposed_by.unwrap_or_else(|| "operator".into()),
    };
    let id = store::prompts::propose(&s.store, &p).await?;
    Ok(Json(json!({ "id": id, "lint": lint, "eval": eval })))
}

#[utoipa::path(
    post,
    path = "/api/v1/prompts/{id}/approve",
    tag = "prompts",
    params(("id" = String, Path, description = "Prompt version UUID")),
    request_body = DecidePrompt,
    responses((status = 200, description = "Prompt approved"))
)]
pub async fn approve_prompt(
    State(s): State<ApiState>,
    Path(id): Path<String>,
    Json(b): Json<DecidePrompt>,
) -> Result<Json<Value>, ApiError> {
    let uid = uuid::Uuid::parse_str(&id).map_err(|_| ApiError::bad("bad prompt version id"))?;
    let row = store::prompts::get(&s.store, uid)
        .await?
        .ok_or_else(|| ApiError::not_found("prompt version"))?;
    let lint_ok = row
        .lint_report
        .get("passed")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let eval_ok = row
        .eval_report
        .get("passed")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if !lint_ok || !eval_ok {
        return Err(ApiError::bad(
            "proposal must pass lint and eval before approval",
        ));
    }
    let ok = store::prompts::approve(&s.store, uid, b.decided_by.as_deref()).await?;
    if !ok {
        return Err(ApiError::bad("proposal is not in proposed state"));
    }
    Ok(Json(json!({ "approved": true })))
}

#[utoipa::path(
    post,
    path = "/api/v1/prompts/{id}/reject",
    tag = "prompts",
    params(("id" = String, Path, description = "Prompt version UUID")),
    request_body = DecidePrompt,
    responses((status = 200, description = "Prompt rejected"))
)]
pub async fn reject_prompt(
    State(s): State<ApiState>,
    Path(id): Path<String>,
    Json(b): Json<DecidePrompt>,
) -> Result<Json<Value>, ApiError> {
    let uid = uuid::Uuid::parse_str(&id).map_err(|_| ApiError::bad("bad prompt version id"))?;
    let ok = store::prompts::reject(&s.store, uid, b.decided_by.as_deref()).await?;
    if !ok {
        return Err(ApiError::not_found("prompt version"));
    }
    Ok(Json(json!({ "rejected": true })))
}
