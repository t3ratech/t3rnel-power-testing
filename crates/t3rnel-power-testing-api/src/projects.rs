//! Project CRUD, baseline pinning, scope verification, and rating cube endpoints.

use crate::state::{ApiError, ApiState};
use axum::{
    extract::{Path, Query, State},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use t3rnel_power_testing_core::*;
use t3rnel_power_testing_gateway::validate_resolved_target;
use t3rnel_power_testing_scoring as scoring;
use t3rnel_power_testing_store::{self as store};
use utoipa::ToSchema;

#[derive(Deserialize, ToSchema)]
pub struct CreateProject {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub config: Option<Value>,
}

#[derive(Deserialize, ToSchema)]
pub struct UpdateProject {
    #[serde(default)]
    pub config: Option<Value>,
}

#[derive(Deserialize, ToSchema)]
pub struct PinBaselineBody {
    #[serde(default)]
    pub run_id: Option<String>,
}

#[utoipa::path(
    get,
    path = "/api/v1/projects",
    tag = "projects",
    responses((status = 200, description = "List projects"))
)]
pub async fn list_projects(State(s): State<ApiState>) -> Result<Json<Value>, ApiError> {
    let rows = store::projects::list(&s.store).await?;
    Ok(Json(json!({ "projects": rows })))
}

#[utoipa::path(
    post,
    path = "/api/v1/projects",
    tag = "projects",
    request_body = CreateProject,
    responses((status = 200, description = "Project created"), (status = 400, description = "Bad input"))
)]
pub async fn create_project(
    State(s): State<ApiState>,
    Json(b): Json<CreateProject>,
) -> Result<Json<Value>, ApiError> {
    if b.name.trim().is_empty() {
        return Err(ApiError::bad("project name required"));
    }
    let cfg: store::ProjectConfig = b
        .config
        .map(serde_json::from_value)
        .transpose()
        .map_err(|e| ApiError::bad(format!("bad config: {e}")))?
        .unwrap_or_default();
    let row = store::projects::create(&s.store, b.name.trim(), &b.description, &cfg).await?;
    Ok(Json(json!(row)))
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{id}",
    tag = "projects",
    params(("id" = String, Path, description = "Project ID")),
    responses((status = 200, description = "Project"), (status = 404, description = "Not found"))
)]
pub async fn get_project(
    State(s): State<ApiState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let pid = ProjectId::parse(&id).map_err(|_| ApiError::bad("bad project id"))?;
    let row = store::projects::get(&s.store, pid)
        .await?
        .ok_or_else(|| ApiError::not_found("project"))?;
    Ok(Json(json!(row)))
}

#[utoipa::path(
    patch,
    path = "/api/v1/projects/{id}",
    tag = "projects",
    params(("id" = String, Path, description = "Project ID")),
    request_body = UpdateProject,
    responses((status = 200, description = "Project updated"))
)]
pub async fn update_project(
    State(s): State<ApiState>,
    Path(id): Path<String>,
    Json(b): Json<UpdateProject>,
) -> Result<Json<Value>, ApiError> {
    let pid = ProjectId::parse(&id).map_err(|_| ApiError::bad("bad project id"))?;
    if let Some(cfg) = b.config {
        let cfg: store::ProjectConfig =
            serde_json::from_value(cfg).map_err(|e| ApiError::bad(format!("bad config: {e}")))?;
        store::projects::update_config(&s.store, pid, &cfg).await?;
    }
    let row = store::projects::get(&s.store, pid)
        .await?
        .ok_or_else(|| ApiError::not_found("project"))?;
    Ok(Json(json!(row)))
}

#[utoipa::path(
    post,
    path = "/api/v1/projects/{id}/baseline",
    tag = "projects",
    params(("id" = String, Path, description = "Project ID")),
    request_body = PinBaselineBody,
    responses((status = 200, description = "Baseline pinned or cleared"))
)]
pub async fn pin_baseline(
    State(s): State<ApiState>,
    Path(id): Path<String>,
    Json(b): Json<PinBaselineBody>,
) -> Result<Json<Value>, ApiError> {
    let pid = ProjectId::parse(&id).map_err(|_| ApiError::bad("bad project id"))?;
    let rid = b
        .run_id
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(RunId::parse)
        .transpose()
        .map_err(|_| ApiError::bad("bad run_id"))?;

    let updated = store::projects::pin_baseline(&s.store, pid, rid)
        .await
        .map_err(|e| ApiError::bad(e.to_string()))?
        .ok_or_else(|| ApiError::not_found("project"))?;
    Ok(Json(json!({ "project": updated, "baseline_run_id": updated.baseline_run_id })))
}

// ---------- scope verification ----------

#[derive(Deserialize, ToSchema)]
pub struct VerifyScopeBody {
    pub target_url: String,
    #[serde(default = "default_scope_mode")]
    pub mode: String,
    #[serde(default)]
    pub expected_token: Option<String>,
    #[serde(default = "default_issuer")]
    pub issued_by: String,
    #[serde(default = "default_att_hours")]
    pub hours: i64,
    #[serde(default)]
    pub env: Option<String>,
}

fn default_scope_mode() -> String {
    "well_known".into()
}
fn default_issuer() -> String {
    "operator".into()
}
fn default_att_hours() -> i64 {
    24
}

#[utoipa::path(
    post,
    path = "/api/v1/projects/{pid}/scope/verify",
    tag = "projects",
    params(("pid" = String, Path, description = "Project ID")),
    request_body = VerifyScopeBody,
    responses((status = 200, description = "Scope verification outcome"))
)]
pub async fn verify_project_scope(
    State(s): State<ApiState>,
    Path(pid): Path<String>,
    Json(b): Json<VerifyScopeBody>,
) -> Result<Json<Value>, ApiError> {
    let pid = ProjectId::parse(&pid).map_err(|_| ApiError::bad("bad project id"))?;
    let _proj = store::projects::get(&s.store, pid)
        .await?
        .ok_or_else(|| ApiError::not_found("project"))?;
    let parsed = url::Url::parse(b.target_url.trim())
        .map_err(|_| ApiError::bad("target_url must be a valid http/https URL"))?;

    let cfg = s.config.read().await.clone();
    let allow_local = matches!(b.env.as_deref(), Some(e) if e.eq_ignore_ascii_case("local"))
        && cfg.local_only;
    let check_env = if allow_local {
        EnvironmentTag::Local
    } else {
        EnvironmentTag::Staging
    };
    validate_resolved_target(parsed.as_str(), check_env, !allow_local)
        .await
        .map_err(ApiError::bad)?;

    let origin = parsed.origin().ascii_serialization();
    if b.mode.eq_ignore_ascii_case("attestation") {
        return issue_scope_attestation(&s, &cfg, pid, &parsed, &origin, &b).await;
    }

    let tok = b
        .expected_token
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .ok_or_else(|| ApiError::bad("expected_token is required for ownership verification"))?;

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(6))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| ApiError::from(anyhow::anyhow!(e)))?;

    if b.mode.eq_ignore_ascii_case("dns_txt") {
        return verify_dns_txt(&s, &client, pid, &parsed, &origin, tok, &b).await;
    }
    verify_well_known(&s, &client, pid, &origin, tok, &b).await
}

async fn issue_scope_attestation(
    s: &ApiState,
    cfg: &EngineConfig,
    pid: ProjectId,
    parsed: &url::Url,
    origin: &str,
    b: &VerifyScopeBody,
) -> Result<Json<Value>, ApiError> {
    let mk = cfg.resolve_vault_master_key()?;
    let proof = store::projects::latest_scope_attestation(&s.store, pid, origin).await?;
    if proof.is_none() && !cfg.local_only {
        return Err(ApiError::bad(
            "verify domain ownership via well_known or dns_txt before issuing attestation",
        ));
    }
    let expires = chrono::Utc::now() + chrono::Duration::hours(b.hours.clamp(1, 720));
    let att_id = format!("att-{}", uuid::Uuid::now_v7());
    let att = SignedAttestation::issue(att_id, parsed.as_str(), &b.issued_by, expires, mk.as_bytes())
        .map_err(|e| ApiError::bad(format!("attestation issue failed: {e}")))?;
    let verified = att.verify(parsed.as_str(), mk.as_bytes()).unwrap_or(false);
    Ok(Json(json!({
        "project_id": pid,
        "mode": "attestation",
        "verified": verified,
        "target_url": parsed.as_str(),
        "ownership_proof_id": proof.map(|p| p.id),
        "attestation": att,
    })))
}

async fn verify_well_known(
    s: &ApiState,
    client: &reqwest::Client,
    pid: ProjectId,
    origin: &str,
    tok: &str,
    b: &VerifyScopeBody,
) -> Result<Json<Value>, ApiError> {
    let base = origin.trim_end_matches('/');
    let candidates = [
        format!("{base}/.well-known/t3pt-ownership"),
    ];
    let mut last_status = 0u16;
    let mut last_url = candidates[0].clone();
    let mut last_excerpt = String::new();

    for url in candidates {
        last_url = url.clone();
        if let Ok(resp) = client.get(&url).send().await {
            last_status = resp.status().as_u16();
            let text = resp.text().await.unwrap_or_default();
            last_excerpt = text.chars().take(400).collect();
            let matched = (200..300).contains(&last_status)
                && text
                    .split_whitespace()
                    .any(|w| constant_time_eq(w.as_bytes(), tok.as_bytes()));
            if matched {
                let expires = chrono::Utc::now() + chrono::Duration::hours(b.hours.clamp(1, 720));
                let row = store::projects::record_scope_attestation(
                    &s.store,
                    pid,
                    origin,
                    "well_known",
                    &sha512_hex(tok.as_bytes()),
                    &b.issued_by,
                    expires,
                )
                .await?;
                return Ok(Json(json!({
                    "project_id": pid,
                    "mode": "well_known",
                    "url": url,
                    "status": last_status,
                    "verified": true,
                    "attestation_id": row.id,
                    "excerpt": last_excerpt,
                })));
            }
            if last_status != 404 {
                break;
            }
        }
    }

    Ok(Json(json!({
        "project_id": pid,
        "mode": "well_known",
        "url": last_url,
        "status": last_status,
        "verified": false,
        "excerpt": last_excerpt,
    })))
}

async fn verify_dns_txt(
    s: &ApiState,
    client: &reqwest::Client,
    pid: ProjectId,
    parsed: &url::Url,
    origin: &str,
    tok: &str,
    b: &VerifyScopeBody,
) -> Result<Json<Value>, ApiError> {
    let host = parsed
        .host_str()
        .map(|h| h.trim_end_matches('.').to_ascii_lowercase())
        .ok_or_else(|| ApiError::bad("target_url missing host"))?;
    let record_name = format!("_t3pt.{host}");
    let doh_url = format!(
        "https://cloudflare-dns.com/dns-query?name={}&type=TXT",
        urlencoding::encode(&record_name)
    );
    let resp = client
        .get(&doh_url)
        .header("Accept", "application/dns-json")
        .send()
        .await;

    let mut matched = false;
    let mut records = Vec::new();
    if let Ok(r) = resp {
        if r.status().is_success() {
            if let Ok(v) = r.json::<Value>().await {
                if let Some(answers) = v.get("Answer").and_then(Value::as_array) {
                    for ans in answers {
                        if let Some(data) = ans.get("data").and_then(Value::as_str) {
                            let clean = data.trim().trim_matches('"').to_string();
                            if clean
                                .split_whitespace()
                                .any(|w| constant_time_eq(w.as_bytes(), tok.as_bytes()))
                            {
                                matched = true;
                            }
                            records.push(clean);
                        }
                    }
                }
            }
        }
    }

    let mut attestation_id = None;
    if matched {
        let expires = chrono::Utc::now() + chrono::Duration::hours(b.hours.clamp(1, 720));
        let row = store::projects::record_scope_attestation(
            &s.store,
            pid,
            origin,
            "dns_txt",
            &sha512_hex(tok.as_bytes()),
            &b.issued_by,
            expires,
        )
        .await?;
        attestation_id = Some(row.id);
    }

    Ok(Json(json!({
        "project_id": pid,
        "mode": "dns_txt",
        "record": record_name,
        "verified": matched,
        "records": records,
        "attestation_id": attestation_id,
    })))
}

// ---------- ratings / surfaces / personas / journeys ----------

#[derive(Deserialize)]
pub struct RatingsQuery {
    #[serde(default)]
    pub run_id: Option<String>,
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{pid}/ratings",
    tag = "projects",
    params(("pid" = String, Path, description = "Project ID"), ("run_id" = Option<String>, Query, description = "Optional run ID")),
    responses((status = 200, description = "Rating cube and baseline diff"))
)]
pub async fn project_ratings(
    State(s): State<ApiState>,
    Path(pid): Path<String>,
    Query(q): Query<RatingsQuery>,
) -> Result<Json<Value>, ApiError> {
    let pid = ProjectId::parse(&pid).map_err(|_| ApiError::bad("bad project id"))?;
    let rid = q
        .run_id
        .as_deref()
        .filter(|v| !v.trim().is_empty())
        .map(RunId::parse)
        .transpose()
        .map_err(|_| ApiError::bad("bad run_id"))?;
    let cube = scoring::compute_rating_cube(&s.store, pid, rid).await?;
    Ok(Json(json!(cube)))
}
