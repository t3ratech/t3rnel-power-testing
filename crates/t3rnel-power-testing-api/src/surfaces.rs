//! Target surface, persona, and journey CRUD + execution endpoints.

use crate::state::{ApiError, ApiState};
use axum::{
    extract::{Path, State},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;
use t3rnel_power_testing_agent::ExecutorDeps as AgentExecutorDeps;
use t3rnel_power_testing_conductor::{
    apply_browser_prefs, build_surface_driver, effective_config, project_config,
};
use t3rnel_power_testing_core::*;
use t3rnel_power_testing_gateway::{Gateway, GatewayDriverHandle, GatewayHttpClient, SessionSpec};
use t3rnel_power_testing_journey as journey;
use t3rnel_power_testing_store::{self as store};
use utoipa::ToSchema;

#[utoipa::path(
    get,
    path = "/api/v1/projects/{pid}/surfaces",
    tag = "surfaces",
    params(("pid" = String, Path, description = "Project ID")),
    responses((status = 200, description = "Surfaces"))
)]
pub async fn list_surfaces(
    State(s): State<ApiState>,
    Path(pid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let pid = ProjectId::parse(&pid).map_err(|_| ApiError::bad("bad project id"))?;
    let rows = store::misc::surfaces_for_project(&s.store, pid).await?;
    Ok(Json(json!({ "surfaces": rows })))
}

#[derive(Deserialize, ToSchema)]
pub struct CreateSurface {
    pub name: String,
    #[serde(default = "default_surface_kind")]
    pub kind: String,
    #[serde(default)]
    pub base: Option<String>,
    #[serde(default)]
    pub package: Option<String>,
    #[serde(default)]
    pub driver: Option<String>,
    #[serde(default)]
    pub proxy: bool,
    #[serde(default = "default_env")]
    pub env: String,
}

fn default_surface_kind() -> String {
    "web_consumer".into()
}
fn default_env() -> String {
    "local".into()
}

fn parse_surface_kind(raw: &str) -> SurfaceKind {
    let norm = raw.trim().to_ascii_lowercase().replace('.', "_");
    serde_json::from_value::<SurfaceKind>(Value::String(norm))
        .unwrap_or_else(|_| SurfaceKind::Other(raw.trim().to_string()))
}

#[utoipa::path(
    post,
    path = "/api/v1/projects/{pid}/surfaces",
    tag = "surfaces",
    params(("pid" = String, Path, description = "Project ID")),
    request_body = CreateSurface,
    responses((status = 200, description = "Surface created"))
)]
pub async fn create_surface(
    State(s): State<ApiState>,
    Path(pid): Path<String>,
    Json(b): Json<CreateSurface>,
) -> Result<Json<Value>, ApiError> {
    let pid = ProjectId::parse(&pid).map_err(|_| ApiError::bad("bad project id"))?;
    if b.name.trim().is_empty() {
        return Err(ApiError::bad("surface name required"));
    }
    let kind = parse_surface_kind(&b.kind);
    let driver = b.driver.as_deref().and_then(BrowserDriverKind::parse);
    let env = serde_json::from_value::<EnvironmentTag>(Value::String(b.env.to_ascii_lowercase()))
        .unwrap_or(EnvironmentTag::Local);
    let surface = Surface {
        id: SurfaceId::new(),
        project_id: pid,
        kind,
        name: b.name.trim().to_string(),
        base: b.base.filter(|v| !v.trim().is_empty()),
        package: b.package.filter(|v| !v.trim().is_empty()),
        driver,
        proxy_of: None,
        proxy: b.proxy,
        env,
        created_at: chrono::Utc::now(),
    };
    store::misc::upsert_surface(&s.store, &surface).await?;
    Ok(Json(json!(surface)))
}

#[derive(Deserialize, ToSchema)]
pub struct UpdateSurface {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub base: Option<String>,
    #[serde(default)]
    pub package: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub driver: Option<String>,
    #[serde(default)]
    pub env: Option<String>,
    #[serde(default)]
    pub proxy: Option<bool>,
}

#[utoipa::path(
    patch,
    path = "/api/v1/projects/{pid}/surfaces/{sid}",
    tag = "surfaces",
    params(("pid" = String, Path, description = "Project ID"), ("sid" = String, Path, description = "Surface ID")),
    request_body = UpdateSurface,
    responses((status = 200, description = "Surface updated"), (status = 404, description = "Not found"))
)]
pub async fn update_surface(
    State(s): State<ApiState>,
    Path((pid, sid)): Path<(String, String)>,
    Json(b): Json<UpdateSurface>,
) -> Result<Json<Value>, ApiError> {
    let pid = ProjectId::parse(&pid).map_err(|_| ApiError::bad("bad project id"))?;
    let sid = SurfaceId::parse(&sid).map_err(|_| ApiError::bad("bad surface id"))?;
    let mut surface = store::misc::get_surface(&s.store, sid)
        .await?
        .ok_or_else(|| ApiError::not_found("surface"))?;
    if surface.project_id != pid {
        return Err(ApiError::not_found("surface"));
    }
    if let Some(name) = b.name {
        if name.trim().is_empty() {
            return Err(ApiError::bad("surface name required"));
        }
        surface.name = name.trim().to_string();
    }
    if let Some(base) = b.base {
        surface.base = if base.trim().is_empty() {
            None
        } else {
            Some(base.trim().to_string())
        };
    }
    if let Some(package) = b.package {
        surface.package = if package.trim().is_empty() {
            None
        } else {
            Some(package.trim().to_string())
        };
    }
    if let Some(kind) = b.kind {
        surface.kind = parse_surface_kind(&kind);
    }
    if let Some(driver) = b.driver {
        surface.driver = if driver.trim().is_empty() {
            None
        } else {
            Some(
                BrowserDriverKind::parse(driver.trim())
                    .ok_or_else(|| ApiError::bad(format!("unknown driver: {driver}")))?,
            )
        };
    }
    if let Some(env) = b.env {
        surface.env = serde_json::from_value::<EnvironmentTag>(Value::String(env.to_ascii_lowercase()))
            .unwrap_or(EnvironmentTag::Local);
    }
    if let Some(proxy) = b.proxy {
        surface.proxy = proxy;
    }
    store::misc::upsert_surface(&s.store, &surface).await?;
    Ok(Json(json!(surface)))
}

pub(crate) async fn resolve_surface_ref(
    store: &store::Store,
    pid: ProjectId,
    raw: &str,
) -> Result<Option<Surface>, ApiError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if let Ok(sid) = SurfaceId::parse(trimmed) {
        if let Some(s) = store::misc::get_surface(store, sid).await? {
            if s.project_id == pid {
                return Ok(Some(s));
            }
        }
    }
    let surfaces = store::misc::surfaces_for_project(store, pid).await?;
    let needle = trimmed.to_ascii_lowercase();
    let norm = needle.replace('_', ".");
    Ok(surfaces.into_iter().find(|s| {
        s.name.eq_ignore_ascii_case(trimmed)
            || s.kind.as_str().eq_ignore_ascii_case(&norm)
            || s.name.to_ascii_lowercase().replace([' ', '_'], "-") == needle.replace([' ', '_'], "-")
    }))
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{pid}/surfaces/{sid}/latest-summary",
    tag = "surfaces",
    params(
        ("pid" = String, Path, description = "Project ID"),
        ("sid" = String, Path, description = "Surface ID or surface name/kind slug")
    ),
    responses((status = 200, description = "Latest run outputs, findings, claims, observations, and ratings scoped to surface"), (status = 404, description = "Not found"))
)]
pub async fn latest_surface_summary(
    State(s): State<ApiState>,
    Path((pid, sid)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let pid = ProjectId::parse(&pid).map_err(|_| ApiError::bad("bad project id"))?;
    let surface = resolve_surface_ref(&s.store, pid, &sid)
        .await?
        .ok_or_else(|| ApiError::not_found("surface"))?;

    let runs = store::runs::list_for_project(&s.store, pid).await?;
    let latest_run = runs
        .iter()
        .find(|r| r.state != "draft")
        .or_else(|| runs.first())
        .cloned();

    let run_id = latest_run.as_ref().map(|r| r.id);
    let findings =
        store::findings::for_project_filtered(&s.store, pid, None, Some(surface.id), run_id, None)
            .await?;
    let all_project_findings = if findings.is_empty() {
        store::findings::for_project_filtered(&s.store, pid, None, Some(surface.id), None, None)
            .await?
    } else {
        findings.clone()
    };
    let claims = store::claims::for_project_filtered(&s.store, pid, None, Some(surface.id)).await?;
    let observations =
        store::observations::for_run_surface(&s.store, run_id, Some(surface.id), 40).await?;

    let cube = t3rnel_power_testing_scoring::compute_rating_cube(&s.store, pid, run_id).await?;
    let surface_cells: Vec<_> = cube
        .cells
        .into_iter()
        .filter(|c| {
            c.surface.eq_ignore_ascii_case(&surface.name)
                || c.surface == surface.id.to_string()
        })
        .collect();

    Ok(Json(json!({
        "project_id": pid,
        "surface": surface,
        "latest_run": latest_run,
        "observations": observations,
        "findings": all_project_findings,
        "claims": claims,
        "rating_cells": surface_cells,
        "overall_grade": cube.overall_grade,
        "overall_score": cube.overall_score,
        "insufficient_data": cube.insufficient_data,
        "counts": {
            "observations": observations.len(),
            "findings": all_project_findings.len(),
            "claims": claims.len(),
        }
    })))
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{pid}/personas",
    tag = "personas",
    params(("pid" = String, Path, description = "Project ID")),
    responses((status = 200, description = "Personas"))
)]
pub async fn list_personas(
    State(s): State<ApiState>,
    Path(pid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let pid = ProjectId::parse(&pid).map_err(|_| ApiError::bad("bad project id"))?;
    let rows = store::misc::personas_for_project(&s.store, pid).await?;
    Ok(Json(json!({ "personas": rows })))
}

#[derive(Deserialize, ToSchema)]
pub struct CreatePersona {
    pub name: String,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub credential_refs: Vec<String>,
    #[serde(default)]
    pub locale: Option<String>,
    #[serde(default)]
    pub theme: Option<String>,
    #[serde(default)]
    pub viewport: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
}

#[utoipa::path(
    post,
    path = "/api/v1/projects/{pid}/personas",
    tag = "personas",
    params(("pid" = String, Path, description = "Project ID")),
    request_body = CreatePersona,
    responses((status = 200, description = "Persona created"))
)]
pub async fn create_persona(
    State(s): State<ApiState>,
    Path(pid): Path<String>,
    Json(b): Json<CreatePersona>,
) -> Result<Json<Value>, ApiError> {
    let pid = ProjectId::parse(&pid).map_err(|_| ApiError::bad("bad project id"))?;
    let p = Persona {
        id: PersonaId::new(),
        project_id: pid,
        name: b.name,
        role: b.role,
        surfaces: vec![],
        credential_refs: b.credential_refs,
        locale: b.locale,
        theme: b.theme,
        viewport: b.viewport,
        notes: b.notes,
    };
    store::misc::upsert_persona(&s.store, &p).await?;
    Ok(Json(json!(p)))
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{pid}/journeys",
    tag = "journeys",
    params(("pid" = String, Path, description = "Project ID")),
    responses((status = 200, description = "Journeys"))
)]
pub async fn list_journeys(
    State(s): State<ApiState>,
    Path(pid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let pid = ProjectId::parse(&pid).map_err(|_| ApiError::bad("bad project id"))?;
    let rows = store::misc::journeys_for_project(&s.store, pid).await?;
    Ok(Json(json!({ "journeys": rows })))
}

#[derive(Deserialize)]
pub struct CreateJourney {
    pub name: String,
    #[serde(default)]
    pub claim_ids: Vec<ClaimId>,
    #[serde(default)]
    pub personas: Vec<PersonaId>,
    #[serde(default)]
    pub steps: Vec<JourneyStep>,
    #[serde(default = "default_happy")]
    pub variant: String,
    #[serde(default)]
    pub repeat: u32,
    #[serde(default)]
    pub cleanup: Vec<JourneyStep>,
    #[serde(default)]
    pub intent: Option<String>,
}

fn default_happy() -> String {
    "happy".into()
}

#[utoipa::path(
    post,
    path = "/api/v1/projects/{pid}/journeys",
    tag = "journeys",
    params(("pid" = String, Path, description = "Project ID")),
    request_body = Value,
    responses((status = 200, description = "Journey created"))
)]
pub async fn create_journey(
    State(s): State<ApiState>,
    Path(pid): Path<String>,
    Json(b): Json<CreateJourney>,
) -> Result<Json<Value>, ApiError> {
    let pid = ProjectId::parse(&pid).map_err(|_| ApiError::bad("bad project id"))?;
    let now = chrono::Utc::now();
    let j = Journey {
        id: JourneyId::new(),
        project_id: pid,
        name: b.name,
        claim_ids: b.claim_ids,
        personas: b.personas,
        steps: b.steps,
        variant: b.variant,
        repeat: b.repeat,
        cleanup: b.cleanup,
        intent: b.intent,
        created_at: now,
        updated_at: now,
    };
    store::misc::upsert_journey(&s.store, &j).await?;
    Ok(Json(json!(j)))
}

#[derive(Deserialize, Default, ToSchema)]
pub struct RunJourneyBody {
    #[serde(default)]
    pub run_id: Option<String>,
}

#[utoipa::path(
    post,
    path = "/api/v1/journeys/{id}/run",
    tag = "journeys",
    params(("id" = String, Path, description = "Journey ID")),
    request_body = RunJourneyBody,
    responses((status = 200, description = "Journey execution result"))
)]
pub async fn run_journey(
    State(s): State<ApiState>,
    Path(id): Path<String>,
    body: Option<Json<RunJourneyBody>>,
) -> Result<Json<Value>, ApiError> {
    let jid = JourneyId::parse(&id).map_err(|_| ApiError::bad("bad journey id"))?;
    let j = store::misc::get_journey(&s.store, jid)
        .await?
        .ok_or_else(|| ApiError::not_found("journey"))?;

    let run_id = match body
        .and_then(|b| b.0.run_id)
        .filter(|v| !v.trim().is_empty())
    {
        Some(raw) => RunId::parse(&raw).map_err(|_| ApiError::bad("bad run_id"))?,
        None => {
            store::runs::create(
                &s.store,
                &store::NewRun {
                    project_id: j.project_id,
                    name: format!("journey-{}", j.name),
                    max_cycles: 1,
                    config: json!({ "journey_id": j.id.to_string() }),
                },
            )
            .await?
            .id
        }
    };

    let cfg = s.config.read().await.clone();
    let mk = cfg.resolve_vault_master_key().ok();
    let gw = AgentExecutorDeps::build_gateway_for_project(
        &s.store,
        s.host.clone(),
        j.project_id,
        mk,
    )
    .await;

    let surfaces = store::misc::surfaces_for_project(&s.store, j.project_id)
        .await
        .unwrap_or_default();
    let primary_base = surfaces.iter().find_map(|sf| sf.base.clone());
    let primary_env = surfaces
        .first()
        .map(|sf| sf.env)
        .unwrap_or(if cfg.local_only {
            EnvironmentTag::Local
        } else {
            EnvironmentTag::Staging
        });

    let drivers: Arc<tokio::sync::RwLock<HashMap<SurfaceId, Arc<GatewayDriverHandle>>>> =
        Default::default();
    if j.steps.iter().any(|st| matches!(st.hop, HopKind::Ui { .. })) {
        let proj_cfg = project_config(&s.store, j.project_id).await;
        let eff_cfg = effective_config(&cfg, proj_cfg.as_ref());
        open_gateway_drivers(&eff_cfg, proj_cfg.as_ref(), &gw, &surfaces, &drivers, run_id).await;
    }

    let j_deps = journey::ExecutorDeps {
        http: GatewayHttpClient::new(gw, primary_env),
        env: primary_env,
        base_url: primary_base,
        drivers: drivers.clone(),
        actor: Some(Arc::new(journey::DriverActorRunner {
            drivers: drivers.clone(),
            store: s.store.clone(),
            run_id,
        })),
        checks: Some(Arc::new(journey::StoreCheckRunner {
            store: s.store.clone(),
            run_id,
        })),
        witness: Some(Arc::new(journey::StoreWitnessRunner::from_config(
            &cfg,
            s.store.clone(),
        ))),
        journey_lookup: Some(Arc::new(journey::StoreJourneyLookup {
            store: s.store.clone(),
            project_id: j.project_id,
        })),
    };
    let ctx = journey::RunCtx::new(run_id, ContextId::new(), 1);
    let res = journey::execute(&j, &j_deps, &ctx).await;
    close_gateway_drivers(&drivers).await;
    let res = res?;

    Ok(Json(json!({
        "journey_id": res.journey_id,
        "run_id": run_id,
        "verified": res.verified,
        "failure": res.failure,
        "trace": res.trace,
    })))
}

async fn open_gateway_drivers(
    cfg: &EngineConfig,
    project: Option<&store::ProjectConfig>,
    gw: &Arc<Gateway>,
    surfaces: &[Surface],
    drivers: &Arc<tokio::sync::RwLock<HashMap<SurfaceId, Arc<GatewayDriverHandle>>>>,
    run_id: RunId,
) {
    for surf in surfaces {
        if drivers.read().await.contains_key(&surf.id) {
            continue;
        }
        let Some(driver) = build_surface_driver(cfg, surf) else {
            continue;
        };
        let mut spec = SessionSpec {
            profile: cfg.session_profile.clone(),
            start_url: surf.base.clone().or_else(|| surf.package.clone()),
            tab_key: Some(surf.id.to_string()),
            ..Default::default()
        };
        if let Some(prefs) = project.and_then(|c| c.browser.as_ref()) {
            apply_browser_prefs(&mut spec, prefs, run_id);
        }
        if let Ok(handle) =
            GatewayDriverHandle::open(gw.clone(), surf, run_id, AgentRole::Actor, driver, spec)
                .await
        {
            drivers.write().await.insert(surf.id, Arc::new(handle));
        }
    }
}

async fn close_gateway_drivers(
    drivers: &Arc<tokio::sync::RwLock<HashMap<SurfaceId, Arc<GatewayDriverHandle>>>>,
) {
    let all: Vec<_> = drivers.write().await.drain().map(|(_, h)| h).collect();
    for handle in all {
        let _ = handle.close().await;
    }
}
