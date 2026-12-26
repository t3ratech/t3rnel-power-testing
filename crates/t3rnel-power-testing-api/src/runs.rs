//! Run lifecycle, BroadcastStream SSE event streaming, emergency kill, SARIF/JUnit reports, and hardened artefacts.

use crate::state::{ApiError, ApiState};
use axum::{
    body::Body,
    extract::{Path, Query, State},
    http::{header, HeaderValue, StatusCode},
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse, Response,
    },
    Json,
};
use futures::{stream, StreamExt as _};
use serde::Deserialize;
use serde_json::{json, Value};
use std::convert::Infallible;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use t3rnel_power_testing_bugzoo as bugzoo;
use t3rnel_power_testing_core::*;
use t3rnel_power_testing_scoring as scoring;
use t3rnel_power_testing_store::{self as store};
use tokio::sync::OwnedSemaphorePermit;
use tokio_stream::wrappers::errors::BroadcastStreamRecvError;
use tokio_stream::wrappers::BroadcastStream;
use utoipa::ToSchema;

#[derive(Deserialize, ToSchema)]
pub struct CreateRun {
    pub name: String,
    #[serde(default = "default_cycles")]
    pub max_cycles: u32,
    #[serde(default)]
    pub config: Option<Value>,
    #[serde(default)]
    pub auto_start: bool,
}

fn default_cycles() -> u32 {
    12
}

#[utoipa::path(
    get,
    path = "/api/v1/runs",
    tag = "runs",
    responses((status = 200, description = "Recent runs"))
)]
pub async fn list_recent_runs(State(s): State<ApiState>) -> Result<Json<Value>, ApiError> {
    let rows = store::runs::list_recent(&s.store, 50).await?;
    Ok(Json(json!({ "runs": rows })))
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{pid}/runs",
    tag = "runs",
    params(("pid" = String, Path, description = "Project ID")),
    responses((status = 200, description = "Project runs"))
)]
pub async fn list_runs(
    State(s): State<ApiState>,
    Path(pid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let pid = ProjectId::parse(&pid).map_err(|_| ApiError::bad("bad project id"))?;
    let rows = store::runs::list_for_project(&s.store, pid).await?;
    Ok(Json(json!({ "runs": rows })))
}

#[utoipa::path(
    post,
    path = "/api/v1/projects/{pid}/runs",
    tag = "runs",
    params(("pid" = String, Path, description = "Project ID")),
    request_body = CreateRun,
    responses((status = 200, description = "Run created"))
)]
pub async fn create_run(
    State(s): State<ApiState>,
    Path(pid): Path<String>,
    Json(b): Json<CreateRun>,
) -> Result<Json<Value>, ApiError> {
    let pid = ProjectId::parse(&pid).map_err(|_| ApiError::bad("bad project id"))?;
    let name = if b.name.trim().is_empty() {
        format!("run-{}", chrono::Utc::now().format("%Y%m%d-%H%M%S"))
    } else {
        b.name.trim().to_string()
    };
    let new = store::NewRun {
        project_id: pid,
        name,
        max_cycles: b.max_cycles.max(1),
        config: b.config.unwrap_or_else(|| json!({})),
    };
    let row = store::runs::create(&s.store, &new).await?;
    let mut launched = false;
    if b.auto_start {
        if let Some(l) = &s.launcher {
            l.launch(row.id, pid).await?;
            launched = true;
        }
    }
    Ok(Json(json!({ "run": row, "launched": launched })))
}

#[utoipa::path(
    get,
    path = "/api/v1/runs/{id}",
    tag = "runs",
    params(("id" = String, Path, description = "Run ID")),
    responses((status = 200, description = "Run details"), (status = 404, description = "Not found"))
)]
pub async fn get_run(
    State(s): State<ApiState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let rid = RunId::parse(&id).map_err(|_| ApiError::bad("bad run id"))?;
    let row = store::runs::get(&s.store, rid)
        .await?
        .ok_or_else(|| ApiError::not_found("run"))?;
    Ok(Json(json!(row)))
}

#[derive(Deserialize, ToSchema)]
pub struct SetState {
    pub state: String,
    #[serde(default)]
    pub cycle: Option<u32>,
}

#[utoipa::path(
    post,
    path = "/api/v1/runs/{id}/state",
    tag = "runs",
    params(("id" = String, Path, description = "Run ID")),
    request_body = SetState,
    responses((status = 200, description = "State updated"))
)]
pub async fn set_run_state(
    State(s): State<ApiState>,
    Path(id): Path<String>,
    Json(b): Json<SetState>,
) -> Result<Json<Value>, ApiError> {
    let rid = RunId::parse(&id).map_err(|_| ApiError::bad("bad run id"))?;
    let state = RunState::parse(&b.state).ok_or_else(|| ApiError::bad("bad state"))?;
    store::runs::set_state(&s.store, rid, state, b.cycle).await?;
    Ok(Json(json!({ "ok": true, "state": state.as_str() })))
}

#[utoipa::path(
    post,
    path = "/api/v1/runs/{id}/start",
    tag = "runs",
    params(("id" = String, Path, description = "Run ID")),
    responses((status = 200, description = "Run started"))
)]
pub async fn start_run(
    State(s): State<ApiState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let rid = RunId::parse(&id).map_err(|_| ApiError::bad("bad run id"))?;
    let run = store::runs::get(&s.store, rid)
        .await?
        .ok_or_else(|| ApiError::not_found("run"))?;
    let launcher = s
        .launcher
        .as_ref()
        .ok_or_else(|| ApiError::bad("no run launcher configured on this server"))?;
    launcher.launch(rid, run.project_id).await?;
    Ok(Json(json!({ "ok": true, "run_id": rid, "started": true })))
}

#[utoipa::path(
    post,
    path = "/api/v1/runs/{id}/pause",
    tag = "runs",
    params(("id" = String, Path, description = "Run ID")),
    responses((status = 200, description = "Run paused"))
)]
pub async fn pause_run(
    State(s): State<ApiState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let rid = RunId::parse(&id).map_err(|_| ApiError::bad("bad run id"))?;
    store::runs::set_state(&s.store, rid, RunState::Paused, None).await?;
    let _ = s
        .bus
        .emit(rid, 0, EventKind::RunPaused, AgentRole::Conductor, json!({}))
        .await;
    Ok(Json(json!({ "ok": true, "state": "paused" })))
}

#[utoipa::path(
    post,
    path = "/api/v1/runs/{id}/resume",
    tag = "runs",
    params(("id" = String, Path, description = "Run ID")),
    responses((status = 200, description = "Run resumed"))
)]
pub async fn resume_run(
    State(s): State<ApiState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let rid = RunId::parse(&id).map_err(|_| ApiError::bad("bad run id"))?;
    let run = store::runs::get(&s.store, rid)
        .await?
        .ok_or_else(|| ApiError::not_found("run not found"))?;
    store::runs::set_state(&s.store, rid, RunState::Running, None).await?;
    let _ = s
        .bus
        .emit(rid, 0, EventKind::RunResumed, AgentRole::Conductor, json!({}))
        .await;
    // A paused loop picks the state change up itself; a run whose loop died (server
    // restart) needs a new one. The launcher refuses a second loop for a run.
    if let Some(l) = &s.launcher {
        l.launch(rid, run.project_id).await?;
    }
    Ok(Json(json!({ "ok": true, "state": "running" })))
}

#[utoipa::path(
    post,
    path = "/api/v1/runs/{id}/stop",
    tag = "runs",
    params(("id" = String, Path, description = "Run ID")),
    responses((status = 200, description = "Run stopped"))
)]
pub async fn stop_run(
    State(s): State<ApiState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let rid = RunId::parse(&id).map_err(|_| ApiError::bad("bad run id"))?;
    store::runs::set_state(&s.store, rid, RunState::Stopped, None).await?;
    let _ = s
        .bus
        .emit(
            rid,
            0,
            EventKind::RunStopped,
            AgentRole::Conductor,
            json!({ "reason": "operator_stop" }),
        )
        .await;
    Ok(Json(json!({ "ok": true, "state": "stopped" })))
}

#[derive(Deserialize, ToSchema)]
pub struct SteerRunBody {
    pub message: String,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub surface_id: Option<String>,
    #[serde(default = "default_steer_by")]
    pub issued_by: String,
}

fn default_steer_by() -> String {
    "operator".into()
}

#[utoipa::path(
    post,
    path = "/api/v1/runs/{id}/steer",
    tag = "runs",
    params(("id" = String, Path, description = "Run ID")),
    request_body = SteerRunBody,
    responses((status = 200, description = "Steer instruction emitted to active agents"), (status = 400, description = "Invalid input"), (status = 404, description = "Run not found"))
)]
pub async fn steer_run(
    State(s): State<ApiState>,
    Path(id): Path<String>,
    Json(b): Json<SteerRunBody>,
) -> Result<Json<Value>, ApiError> {
    let rid = RunId::parse(&id).map_err(|_| ApiError::bad("bad run id"))?;
    let msg = b.message.trim();
    if msg.is_empty() || msg.len() > 4000 {
        return Err(ApiError::bad("steer message must be 1..=4000 characters"));
    }
    let run = store::runs::get(&s.store, rid)
        .await?
        .ok_or_else(|| ApiError::not_found("run"))?;
    let role_filter = match b.role.as_deref().map(str::trim).filter(|r| !r.is_empty()) {
        Some(r) => {
            let parsed = AgentRole::parse(r).ok_or_else(|| ApiError::bad("unknown agent role"))?;
            Some(parsed.as_str().to_string())
        }
        None => None,
    };
    let sid_filter = match b
        .surface_id
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        Some(raw) => {
            let sf = crate::surfaces::resolve_surface_ref(&s.store, run.project_id, raw)
                .await?
                .ok_or_else(|| ApiError::bad(format!("unknown surface '{raw}'")))?;
            Some(sf.id)
        }
        None => None,
    };

    let mut env = EventEnvelope::new(
        rid,
        run.cycle.max(0) as u32,
        EventKind::OperatorSteer,
        AgentRole::Conductor,
    )
    .with_payload(json!({
        "message": msg,
        "role": role_filter,
        "surface_id": sid_filter,
        "issued_by": b.issued_by.trim(),
    }));
    s.bus.publish(&mut env).await?;
    Ok(Json(json!({
        "ok": true,
        "run_id": rid,
        "seq": env.seq,
        "role": role_filter,
        "surface_id": sid_filter,
    })))
}

#[utoipa::path(
    post,
    path = "/api/v1/kill",
    tag = "runs",
    responses((status = 200, description = "All active runs stopped"))
)]
pub async fn kill_all_runs(State(s): State<ApiState>) -> Result<Json<Value>, ApiError> {
    let runs = store::runs::list_recent(&s.store, 200).await?;
    let mut stopped_ids = Vec::new();
    for r in runs {
        let st = r.state_enum();
        if matches!(
            st,
            RunState::Draft | RunState::Preflight | RunState::Mapping | RunState::Running | RunState::Paused
        ) {
            store::runs::set_state(&s.store, r.id, RunState::Stopped, None).await?;
            let _ = s
                .bus
                .emit(
                    r.id,
                    r.cycle.max(0) as u32,
                    EventKind::RunStopped,
                    AgentRole::Conductor,
                    json!({ "reason": "emergency_kill" }),
                )
                .await;
            stopped_ids.push(r.id);
        }
    }
    Ok(Json(json!({
        "ok": true,
        "stopped_count": stopped_ids.len(),
        "stopped_runs": stopped_ids,
    })))
}

#[derive(Deserialize)]
pub struct EventQuery {
    #[serde(default)]
    pub since_seq: Option<i64>,
    #[serde(default)]
    pub limit: Option<i64>,
}

#[utoipa::path(
    get,
    path = "/api/v1/runs/{id}/events",
    tag = "runs",
    params(
        ("id" = String, Path, description = "Run ID"),
        ("since_seq" = Option<i64>, Query, description = "Return events with seq > since_seq"),
        ("limit" = Option<i64>, Query, description = "Max events (1..=500)")
    ),
    responses((status = 200, description = "Run events"))
)]
pub async fn run_events(
    State(s): State<ApiState>,
    Path(id): Path<String>,
    Query(q): Query<EventQuery>,
) -> Result<Json<Value>, ApiError> {
    let rid = RunId::parse(&id).map_err(|_| ApiError::bad("bad run id"))?;
    let limit = q.limit.unwrap_or(500).clamp(1, 500);
    let rows =
        store::events::after(&s.store, rid, q.since_seq.unwrap_or(0), limit, None, None).await?;
    Ok(Json(json!({ "events": rows })))
}

struct SseActiveGuard {
    _permit: OwnedSemaphorePermit,
    active: Arc<AtomicU64>,
}

impl Drop for SseActiveGuard {
    fn drop(&mut self) {
        self.active.fetch_sub(1, Ordering::Relaxed);
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/runs/{id}/events/stream",
    tag = "runs",
    params(
        ("id" = String, Path, description = "Run ID"),
        ("since_seq" = Option<i64>, Query, description = "Initial backfill sequence cursor")
    ),
    responses((status = 200, description = "SSE stream of run events"), (status = 429, description = "Too many SSE connections"))
)]
pub async fn stream_events(
    State(s): State<ApiState>,
    Path(id): Path<String>,
    Query(q): Query<EventQuery>,
) -> Result<Sse<impl futures::Stream<Item = Result<Event, Infallible>>>, ApiError> {
    let rid = RunId::parse(&id).map_err(|_| ApiError::bad("bad run id"))?;
    let permit = s.sse_semaphore.clone().try_acquire_owned().map_err(|_| {
        s.metrics
            .sse_connections_rejected
            .fetch_add(1, Ordering::Relaxed);
        ApiError::too_many_requests("too many active SSE connections")
    })?;

    let rx = s.bus.subscribe();
    let since = q.since_seq.unwrap_or(0).max(0);
    let limit = q.limit.unwrap_or(200).clamp(1, 500);
    let backfill = store::events::after(&s.store, rid, since, limit, None, None).await?;
    let last_seq = backfill.last().map(|e| e.seq).unwrap_or(since);

    s.metrics
        .sse_connections_active
        .fetch_add(1, Ordering::Relaxed);
    let guard = SseActiveGuard {
        _permit: permit,
        active: s.metrics.sse_connections_active.clone(),
    };

    let init_stream = stream::iter(backfill.into_iter().map(|ev| {
        let id = ev.seq.to_string();
        let data = serde_json::to_string(&vec![ev]).unwrap_or_else(|_| "[]".into());
        Ok::<Event, Infallible>(Event::default().event("events").id(id).data(data))
    }));

    let live_rx = BroadcastStream::new(rx);
    let live_stream = stream::unfold(
        (live_rx, rid, last_seq, guard),
        |(mut rx, rid, mut last_seq, guard)| async move {
            loop {
                match rx.next().await {
                    Some(Ok(ev)) => {
                        if ev.run_id == rid && ev.seq > last_seq {
                            last_seq = ev.seq;
                            let id = ev.seq.to_string();
                            let data =
                                serde_json::to_string(&vec![ev]).unwrap_or_else(|_| "[]".into());
                            return Some((
                                Ok::<Event, Infallible>(
                                    Event::default().event("events").id(id).data(data),
                                ),
                                (rx, rid, last_seq, guard),
                            ));
                        }
                    }
                    Some(Err(BroadcastStreamRecvError::Lagged(skipped))) => {
                        let data = json!({ "lagged": skipped }).to_string();
                        return Some((
                            Ok::<Event, Infallible>(Event::default().event("lagged").data(data)),
                            (rx, rid, last_seq, guard),
                        ));
                    }
                    None => return None,
                }
            }
        },
    );

    Ok(Sse::new(init_stream.chain(live_stream)).keep_alive(KeepAlive::default()))
}

#[utoipa::path(
    get,
    path = "/api/v1/runs/{id}/tasks",
    tag = "runs",
    params(("id" = String, Path, description = "Run ID")),
    responses((status = 200, description = "Run tasks"))
)]
pub async fn run_tasks(
    State(s): State<ApiState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let rid = RunId::parse(&id).map_err(|_| ApiError::bad("bad run id"))?;
    let rows = store::tasks::list_for_run(&s.store, rid, 200).await?;
    Ok(Json(json!({ "tasks": rows })))
}

#[utoipa::path(
    get,
    path = "/api/v1/runs/{id}/findings",
    tag = "runs",
    params(("id" = String, Path, description = "Run ID")),
    responses((status = 200, description = "Run findings"))
)]
pub async fn run_findings(
    State(s): State<ApiState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let rid = RunId::parse(&id).map_err(|_| ApiError::bad("bad run id"))?;
    let rows = store::findings::for_run(&s.store, rid).await?;
    Ok(Json(json!({ "findings": rows })))
}

#[derive(Deserialize, Default)]
pub struct ObsQuery {
    #[serde(default)]
    pub surface_id: Option<String>,
    #[serde(default)]
    pub limit: Option<i64>,
}

#[utoipa::path(
    get,
    path = "/api/v1/runs/{id}/observations",
    tag = "runs",
    params(
        ("id" = String, Path, description = "Run ID"),
        ("surface_id" = Option<String>, Query, description = "Filter observations by surface UUID or name"),
        ("limit" = Option<i64>, Query, description = "Max observations (1..=500)")
    ),
    responses((status = 200, description = "Run observations"))
)]
pub async fn run_observations(
    State(s): State<ApiState>,
    Path(id): Path<String>,
    Query(q): Query<ObsQuery>,
) -> Result<Json<Value>, ApiError> {
    let rid = RunId::parse(&id).map_err(|_| ApiError::bad("bad run id"))?;
    let sid = if let Some(raw) = q.surface_id.as_deref().filter(|v| !v.trim().is_empty()) {
        let run = store::runs::get(&s.store, rid)
            .await?
            .ok_or_else(|| ApiError::not_found("run"))?;
        let sf = crate::surfaces::resolve_surface_ref(&s.store, run.project_id, raw)
            .await?
            .ok_or_else(|| ApiError::bad(format!("unknown surface '{raw}'")))?;
        Some(sf.id)
    } else {
        None
    };
    let limit = q.limit.unwrap_or(100).clamp(1, 500);
    let rows = store::observations::for_run_surface(&s.store, Some(rid), sid, limit).await?;
    Ok(Json(json!({ "observations": rows })))
}

#[utoipa::path(
    get,
    path = "/api/v1/runs/{id}/gate",
    tag = "runs",
    params(("id" = String, Path, description = "Run ID")),
    responses((status = 200, description = "Run release gate and live metrics"))
)]
pub async fn run_gate(
    State(s): State<ApiState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let rid = RunId::parse(&id).map_err(|_| ApiError::bad("bad run id"))?;
    let run = store::runs::get(&s.store, rid)
        .await?
        .ok_or_else(|| ApiError::not_found("run"))?;
    let latest = store::gates::latest_for_run(&s.store, rid).await?;
    let live_metrics =
        scoring::compute(&s.store, rid, run.project_id, run.cycle.max(0) as u32).await?;
    Ok(Json(json!({
        "run_id": rid,
        "latest_gate": latest,
        "metrics": live_metrics,
    })))
}

#[derive(Deserialize)]
pub struct ReportQuery {
    #[serde(default = "default_report_fmt")]
    pub format: String,
}

fn default_report_fmt() -> String {
    "json".into()
}

#[utoipa::path(
    get,
    path = "/api/v1/runs/{id}/report",
    tag = "runs",
    params(
        ("id" = String, Path, description = "Run ID"),
        ("format" = Option<String>, Query, description = "json | html | md | sarif | junit")
    ),
    responses((status = 200, description = "Generated run report"), (status = 400, description = "Unknown format"))
)]
pub async fn run_report(
    State(s): State<ApiState>,
    Path(id): Path<String>,
    Query(q): Query<ReportQuery>,
) -> Result<Response, ApiError> {
    let rid = RunId::parse(&id).map_err(|_| ApiError::bad("bad run id"))?;
    let report = bugzoo::build(&s.store, rid).await?;
    match q.format.to_ascii_lowercase().as_str() {
        "json" => Ok(Json(json!(report)).into_response()),
        "html" => {
            let html = bugzoo::render_html(&report)?;
            Ok((
                StatusCode::OK,
                [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                html,
            )
                .into_response())
        }
        "md" | "markdown" => {
            let md = bugzoo::render_markdown(&report)?;
            Ok((
                StatusCode::OK,
                [(header::CONTENT_TYPE, "text/markdown; charset=utf-8")],
                md,
            )
                .into_response())
        }
        "sarif" => {
            let sarif = bugzoo::render_sarif(&report)?;
            let disp = format!("attachment; filename=\"report-{}.sarif.json\"", rid);
            let mut resp = (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "application/sarif+json; charset=utf-8")],
                sarif,
            )
                .into_response();
            if let Ok(val) = HeaderValue::from_str(&disp) {
                resp.headers_mut().insert(header::CONTENT_DISPOSITION, val);
            }
            Ok(resp)
        }
        "junit" | "xml" => {
            let junit = bugzoo::render_junit(&report)?;
            let disp = format!("attachment; filename=\"report-{}.junit.xml\"", rid);
            let mut resp = (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "application/xml; charset=utf-8")],
                junit,
            )
                .into_response();
            if let Ok(val) = HeaderValue::from_str(&disp) {
                resp.headers_mut().insert(header::CONTENT_DISPOSITION, val);
            }
            Ok(resp)
        }
        other => Err(ApiError::bad(format!(
            "unsupported report format '{}'; expected json, html, md, sarif, or junit",
            other
        ))),
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/artefacts/{sha}",
    tag = "artefacts",
    params(("sha" = String, Path, description = "Artefact SHA-512 hex")),
    responses((status = 200, description = "Artefact bytes"), (status = 404, description = "Not found"))
)]
pub async fn get_artefact(
    State(s): State<ApiState>,
    Path(sha): Path<String>,
) -> Result<Response, ApiError> {
    let store_ref = s.store.artefacts();
    let bytes = store_ref
        .get(&sha)
        .map_err(|_| ApiError::not_found("artefact"))?;
    let mime = store_ref.mime_of(&sha);
    let safe_sha: String = sha.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    let disp = format!("attachment; filename=\"{}\"", safe_sha);
    let mut resp = (
        StatusCode::OK,
        [(header::CONTENT_TYPE, mime)],
        Body::from(bytes),
    )
        .into_response();
    let hdrs = resp.headers_mut();
    if let Ok(val) = HeaderValue::from_str(&disp) {
        hdrs.insert(header::CONTENT_DISPOSITION, val);
    }
    hdrs.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    hdrs.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; sandbox"),
    );
    Ok(resp)
}
