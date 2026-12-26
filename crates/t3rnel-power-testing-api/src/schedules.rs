//! Scheduled run CRUD endpoints.

use crate::state::{ApiError, ApiState};
use axum::{
    extract::{Path, State},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use t3rnel_power_testing_core::ProjectId;
use t3rnel_power_testing_store::{self as store, NewSchedule};
use utoipa::ToSchema;
use uuid::Uuid;

#[derive(Deserialize, ToSchema)]
pub struct CreateScheduleBody {
    pub name: String,
    #[serde(default)]
    pub cron_expr: Option<String>,
    #[serde(default)]
    pub interval_secs: Option<i64>,
    #[serde(default = "default_sched_cycles")]
    pub max_cycles: u32,
    #[serde(default)]
    pub config: Option<Value>,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
}

#[derive(Deserialize, ToSchema)]
pub struct UpdateScheduleBody {
    pub enabled: bool,
}

fn default_sched_cycles() -> u32 {
    12
}
fn default_enabled() -> bool {
    true
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{pid}/schedules",
    tag = "schedules",
    params(("pid" = String, Path, description = "Project ID")),
    responses((status = 200, description = "Project schedules"))
)]
pub async fn list_schedules(
    State(s): State<ApiState>,
    Path(pid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let pid = ProjectId::parse(&pid).map_err(|_| ApiError::bad("bad project id"))?;
    let rows = store::schedules::list_for_project(&s.store, pid).await?;
    Ok(Json(json!({ "schedules": rows })))
}

#[utoipa::path(
    post,
    path = "/api/v1/projects/{pid}/schedules",
    tag = "schedules",
    params(("pid" = String, Path, description = "Project ID")),
    request_body = CreateScheduleBody,
    responses((status = 200, description = "Schedule created"), (status = 400, description = "Invalid schedule"))
)]
pub async fn create_schedule(
    State(s): State<ApiState>,
    Path(pid): Path<String>,
    Json(b): Json<CreateScheduleBody>,
) -> Result<Json<Value>, ApiError> {
    let pid = ProjectId::parse(&pid).map_err(|_| ApiError::bad("bad project id"))?;
    let name = b.name.trim();
    if name.is_empty() {
        return Err(ApiError::bad("schedule name is required"));
    }
    let _proj = store::projects::get(&s.store, pid)
        .await?
        .ok_or_else(|| ApiError::not_found("project"))?;

    let new = NewSchedule {
        project_id: pid,
        name: name.to_string(),
        cron_expr: b.cron_expr,
        interval_secs: b.interval_secs,
        max_cycles: b.max_cycles.max(1),
        config: b.config.unwrap_or_else(|| json!({})),
        enabled: b.enabled,
    };
    let row = store::schedules::create(&s.store, &new)
        .await
        .map_err(|e| ApiError::bad(e.to_string()))?;
    Ok(Json(json!({ "schedule": row })))
}

#[utoipa::path(
    patch,
    path = "/api/v1/schedules/{id}",
    tag = "schedules",
    params(("id" = String, Path, description = "Schedule UUID")),
    request_body = UpdateScheduleBody,
    responses((status = 200, description = "Schedule updated"), (status = 404, description = "Not found"))
)]
pub async fn update_schedule(
    State(s): State<ApiState>,
    Path(id): Path<String>,
    Json(b): Json<UpdateScheduleBody>,
) -> Result<Json<Value>, ApiError> {
    let sid = Uuid::parse_str(&id).map_err(|_| ApiError::bad("bad schedule id"))?;
    let row = store::schedules::set_enabled(&s.store, sid, b.enabled)
        .await?
        .ok_or_else(|| ApiError::not_found("schedule"))?;
    Ok(Json(json!({ "schedule": row })))
}

#[utoipa::path(
    delete,
    path = "/api/v1/schedules/{id}",
    tag = "schedules",
    params(("id" = String, Path, description = "Schedule UUID")),
    responses((status = 200, description = "Schedule deleted"), (status = 404, description = "Not found"))
)]
pub async fn delete_schedule(
    State(s): State<ApiState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let sid = Uuid::parse_str(&id).map_err(|_| ApiError::bad("bad schedule id"))?;
    let deleted = store::schedules::delete(&s.store, sid).await?;
    if !deleted {
        return Err(ApiError::not_found("schedule"));
    }
    Ok(Json(json!({ "ok": true })))
}
