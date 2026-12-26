//! System health, version, Prometheus metrics, OpenAPI spec, probes, doctor, vault, and allowlisted settings.

use crate::state::{ApiError, ApiState};
use axum::{
    extract::{Path, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::atomic::Ordering;
use t3rnel_power_testing_core::{
    is_allowed_setting_key, validate_setting_write, EngineConfig, ATTESTATION_ALGO_ID,
    SETTINGS_ALLOWLIST, VAULT_ALGO_ARGON2_ID, VAULT_ALGO_ID,
};
use t3rnel_power_testing_gateway::probe_environment;
use t3rnel_power_testing_host::resolve_llm;
use t3rnel_power_testing_store::{self as store};
use utoipa::{OpenApi, ToSchema};

#[derive(Deserialize, ToSchema)]
pub struct UpsertVault {
    pub name: String,
    pub secret: String,
    #[serde(default = "default_provider")]
    pub provider: String,
}

fn default_provider() -> String {
    "openai".into()
}

#[derive(Deserialize, ToSchema)]
pub struct PutSetting {
    pub value: String,
}

#[derive(OpenApi)]
#[openapi(
    info(
        title = "T3rnel Power Testing Engine API",
        version = "0.1.0",
        description = "Versioned REST + SSE control plane API for autonomous software verification"
    ),
    paths(
        health,
        version,
        metrics,
        openapi_json,
        system_probes,
        system_doctor,
        list_vault,
        upsert_vault,
        delete_vault,
        list_settings,
        put_setting,
        delete_setting,
        crate::projects::list_projects,
        crate::projects::create_project,
        crate::projects::get_project,
        crate::projects::update_project,
        crate::projects::pin_baseline,
        crate::projects::verify_project_scope,
        crate::projects::project_ratings,
        crate::surfaces::list_surfaces,
        crate::surfaces::create_surface,
        crate::surfaces::update_surface,
        crate::surfaces::latest_surface_summary,
        crate::surfaces::list_personas,
        crate::surfaces::create_persona,
        crate::surfaces::list_journeys,
        crate::surfaces::create_journey,
        crate::surfaces::run_journey,
        crate::schedules::list_schedules,
        crate::schedules::create_schedule,
        crate::schedules::update_schedule,
        crate::schedules::delete_schedule,
        crate::runs::list_recent_runs,
        crate::runs::list_runs,
        crate::runs::create_run,
        crate::runs::get_run,
        crate::runs::set_run_state,
        crate::runs::start_run,
        crate::runs::pause_run,
        crate::runs::resume_run,
        crate::runs::stop_run,
        crate::runs::steer_run,
        crate::runs::kill_all_runs,
        crate::runs::run_events,
        crate::runs::stream_events,
        crate::runs::run_tasks,
        crate::runs::run_findings,
        crate::runs::run_observations,
        crate::runs::run_gate,
        crate::runs::run_report,
        crate::runs::get_artefact,
        crate::governance::list_documents,
        crate::governance::list_document_spans,
        crate::governance::ingest_document,
        crate::governance::list_claims,
        crate::governance::list_findings,
        crate::governance::get_finding,
        crate::governance::update_finding,
        crate::governance::report_finding,
        crate::governance::note_finding,
        crate::governance::waive_finding,
        crate::governance::get_claim,
        crate::governance::update_claim,
        crate::governance::list_inbox,
        crate::governance::ask_inbox,
        crate::governance::answer_inbox,
        crate::governance::list_agents,
        crate::governance::list_knowledge,
        crate::governance::search_knowledge,
        crate::governance::promote_knowledge,
        crate::prompts::list_prompt_versions,
        crate::prompts::active_prompts,
        crate::prompts::propose_prompt,
        crate::prompts::approve_prompt,
        crate::prompts::reject_prompt,
        crate::tests_eval::list_tests,
        crate::tests_eval::create_test,
        crate::tests_eval::sabotage_test,
        crate::tests_eval::eval_bugzoo,
        crate::tests_eval::list_interposer_rules,
        crate::tests_eval::create_interposer_rule,
        crate::tests_eval::delete_interposer_rule,
        crate::tests_eval::list_interposer_requests,
        crate::chat::list_chat_threads,
        crate::chat::create_chat_thread,
        crate::chat::list_chat_messages,
        crate::chat::post_chat_message,
        crate::mcp::mcp_http,
        crate::codemode::get_codemode_sdk,
        crate::codemode::exec_codemode,
        crate::sync::sync_status,
        crate::sync::sync_push,
        crate::sync::sync_pull,
        crate::sync::sync_delete
    ),
    components(schemas(
        UpsertVault,
        PutSetting,
        crate::projects::CreateProject,
        crate::projects::UpdateProject,
        crate::projects::PinBaselineBody,
        crate::projects::VerifyScopeBody,
        crate::surfaces::CreateSurface,
        crate::surfaces::UpdateSurface,
        crate::surfaces::CreatePersona,
        crate::surfaces::RunJourneyBody,
        crate::schedules::CreateScheduleBody,
        crate::schedules::UpdateScheduleBody,
        crate::runs::CreateRun,
        crate::runs::SetState,
        crate::runs::SteerRunBody,
        crate::governance::IngestDoc,
        crate::governance::UpdateFinding,
        crate::governance::ReportFinding,
        crate::governance::FindingNote,
        crate::governance::WaiveFindingBody,
        crate::governance::UpdateClaim,
        crate::governance::AskBody,
        crate::governance::AnswerBody,
        crate::governance::PromoteKnowledgeBody,
        crate::prompts::ProposePrompt,
        crate::prompts::DecidePrompt,
        crate::tests_eval::SabotageBody,
        crate::tests_eval::EvalBugZooBody,
        crate::tests_eval::CreateInterposerRule,
        crate::chat::CreateChatThread,
        crate::chat::PostChatMessage,
        crate::mcp::McpJsonRpcRequest,
        crate::codemode::ExecCodeModeBody,
        crate::sync::SyncPushBody,
        crate::sync::SyncPullBody,
        crate::sync::SyncDeleteBody
    ))
)]
pub struct ApiDoc;

#[utoipa::path(
    get,
    path = "/api/v1/openapi.json",
    tag = "system",
    responses((status = 200, description = "OpenAPI JSON specification"))
)]
pub async fn openapi_json() -> Json<Value> {
    Json(serde_json::to_value(ApiDoc::openapi()).unwrap_or_else(|_| json!({})))
}

#[utoipa::path(
    get,
    path = "/api/v1/health",
    tag = "system",
    responses((status = 200, description = "API and database health status"))
)]
pub async fn health(State(s): State<ApiState>) -> Json<Value> {
    let ok = s.store.health().await.is_ok();
    let outage = store::model_outage::current(&s.store).await.ok().flatten();
    Json(json!({
        // Without a sign-in only the times; `system/doctor` says what each model did.
        "model_outage": outage.map(|o| json!({"since": o.since, "last_try": o.last_try})),
        "status": if ok { "ok" } else { "degraded" },
        "backend": s.store.backend_label(),
        "pooled": s.store.pooled,
        "version": env!("CARGO_PKG_VERSION"),
    }))
}

#[utoipa::path(
    get,
    path = "/api/v1/version",
    tag = "system",
    responses((status = 200, description = "Engine build version and backend metadata"))
)]
pub async fn version(State(s): State<ApiState>) -> Json<Value> {
    Json(json!({
        "name": env!("CARGO_PKG_NAME"),
        "version": env!("CARGO_PKG_VERSION"),
        "api_version": "v1",
        "backend": s.store.backend_label(),
    }))
}

#[utoipa::path(
    get,
    path = "/api/v1/metrics",
    tag = "system",
    responses((status = 200, description = "Prometheus text metrics"))
)]
pub async fn metrics(State(s): State<ApiState>) -> Response {
    let mut out = String::new();
    let req_total = s.metrics.requests_total.load(Ordering::Relaxed);
    let auth_denied = s.metrics.requests_auth_denied.load(Ordering::Relaxed);
    let forbidden = s.metrics.requests_forbidden.load(Ordering::Relaxed);
    let err_5xx = s.metrics.requests_server_error.load(Ordering::Relaxed);
    let sse_active = s.metrics.sse_connections_active.load(Ordering::Relaxed);
    let sse_rejected = s.metrics.sse_connections_rejected.load(Ordering::Relaxed);

    let _ = writeln!(out, "# TYPE t3pt_requests_total counter");
    let _ = writeln!(out, "t3pt_requests_total {req_total}");
    let _ = writeln!(out, "# TYPE t3pt_requests_auth_denied_total counter");
    let _ = writeln!(out, "t3pt_requests_auth_denied_total {auth_denied}");
    let _ = writeln!(out, "# TYPE t3pt_requests_forbidden_total counter");
    let _ = writeln!(out, "t3pt_requests_forbidden_total {forbidden}");
    let _ = writeln!(out, "# TYPE t3pt_requests_server_error_total counter");
    let _ = writeln!(out, "t3pt_requests_server_error_total {err_5xx}");
    let _ = writeln!(out, "# TYPE t3pt_sse_connections_active gauge");
    let _ = writeln!(out, "t3pt_sse_connections_active {sse_active}");
    let _ = writeln!(out, "# TYPE t3pt_sse_connections_rejected_total counter");
    let _ = writeln!(out, "t3pt_sse_connections_rejected_total {sse_rejected}");

    if let Ok((projects, runs, findings, claims)) = s.store.counts().await {
        let _ = writeln!(out, "# TYPE t3pt_store_projects gauge");
        let _ = writeln!(out, "t3pt_store_projects {projects}");
        let _ = writeln!(out, "# TYPE t3pt_store_runs gauge");
        let _ = writeln!(out, "t3pt_store_runs {runs}");
        let _ = writeln!(out, "# TYPE t3pt_store_findings gauge");
        let _ = writeln!(out, "t3pt_store_findings {findings}");
        let _ = writeln!(out, "# TYPE t3pt_store_claims gauge");
        let _ = writeln!(out, "t3pt_store_claims {claims}");
    }

    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/plain; version=0.0.4; charset=utf-8")],
        out,
    )
        .into_response()
}

#[utoipa::path(
    get,
    path = "/api/v1/system/probes",
    tag = "system",
    responses((status = 200, description = "Driver, database, vault, and LLM readiness probes"))
)]
pub async fn system_probes(State(s): State<ApiState>) -> Result<Json<Value>, ApiError> {
    let cfg = s.config.read().await.clone();
    let drivers = probe_environment().await;
    let vault_entries = store::vault::list_meta(&s.store).await?;
    let has_vault_llm = vault_entries.iter().any(|v| {
        matches!(
            v.provider.to_ascii_lowercase().as_str(),
            "openai" | "openrouter" | "t3rnel" | "gemini" | "llm"
        )
    });
    let has_cfg_llm = cfg
        .llm_api_key
        .as_deref()
        .is_some_and(|v| !v.trim().is_empty())
        || cfg
            .t3rnel_token
            .as_deref()
            .is_some_and(|v| !v.trim().is_empty());

    let mk_res = cfg.resolve_vault_master_key();
    let vault_algo = mk_res
        .as_ref()
        .map(|k| k.algo_id())
        .unwrap_or(VAULT_ALGO_ID);

    Ok(Json(json!({
        "database": {
            "backend": s.store.backend_label(),
            "pooled": s.store.pooled,
            "healthy": s.store.health().await.is_ok(),
        },
        "security": {
            "vault_algo": vault_algo,
            "supported_vault_algos": [VAULT_ALGO_ID, VAULT_ALGO_ARGON2_ID],
            "attestation_algo": ATTESTATION_ALGO_ID,
            "hash_algo": "sha512",
            "master_key_configured": mk_res.is_ok(),
            "auth_required": !(cfg.local_only && cfg.api_token.is_none()),
        },
        "llm": {
            "configured": has_vault_llm || has_cfg_llm,
            "source": if has_cfg_llm { "config" } else if has_vault_llm { "vault" } else { "none" },
            "tier": cfg.host_tier.as_str(),
        },
        "drivers": drivers,
    })))
}

#[utoipa::path(
    get,
    path = "/api/v1/system/doctor",
    tag = "system",
    responses((status = 200, description = "Detailed host diagnostics"))
)]
pub async fn system_doctor(State(s): State<ApiState>) -> Result<Json<Value>, ApiError> {
    let cfg = s.config.read().await.clone();
    let db_ok = s.store.health().await.is_ok();
    let drivers = probe_environment().await;
    let git_ok = which::which("git").is_ok();
    let docker_ok = which::which("docker").is_ok();
    let mk_ready = cfg.resolve_vault_master_key().is_ok();
    let llm_ready = resolve_llm(&cfg, &s.store).await.is_ok();

    let outage = store::model_outage::current(&s.store).await?;

    let mut checks = vec![
        json!({
            "name": "models_answer",
            "ok": outage.is_none(),
            "detail": outage.map_or("No worker reports that its models are silent".into(), |o| {
                format!("No model answers since {}, last tried {}: {}", o.since, o.last_try, o.why)
            }),
        }),
        json!({
            "name": "database",
            "ok": db_ok,
            "detail": format!("{} (pooled={})", s.store.backend_label(), s.store.pooled),
        }),
        json!({
            "name": "vault_master_key",
            "ok": mk_ready,
            "detail": if mk_ready {
                "Vault master key resolved from OS keyring, 0600 key file, or environment"
            } else {
                "Configure T3PT_VAULT_MASTER_KEY, ~/.t3pt/vault.key (mode 0600), or OS keyring"
            },
        }),
        json!({
            "name": "llm_provider",
            "ok": llm_ready,
            "detail": if llm_ready { "Authoritative LLM provider ready" } else { "No working LLM provider resolved" },
        }),
        json!({
            "name": "git",
            "ok": git_ok,
            "detail": if git_ok { "git CLI found" } else { "git CLI missing" },
        }),
        json!({
            "name": "docker",
            "ok": docker_ok,
            "detail": if docker_ok { "Docker CLI found" } else { "Docker missing (required for containerized scanners)" },
        }),
    ];

    for d in &drivers {
        checks.push(json!({
            "name": format!("driver:{}", d.name),
            "ok": d.available,
            "detail": d.detail,
        }));
    }

    let ok_all = db_ok && git_ok && mk_ready;
    Ok(Json(json!({
        "ok": ok_all,
        "checks": checks,
        "drivers": drivers,
    })))
}

// ---------- secrets vault ----------

#[utoipa::path(
    get,
    path = "/api/v1/vault",
    tag = "vault",
    responses((status = 200, description = "List vault entries without secret material"))
)]
pub async fn list_vault(State(s): State<ApiState>) -> Result<Json<Value>, ApiError> {
    let entries = store::vault::list_meta(&s.store).await?;
    Ok(Json(json!({ "entries": entries })))
}

#[utoipa::path(
    post,
    path = "/api/v1/vault",
    tag = "vault",
    request_body = UpsertVault,
    responses((status = 200, description = "Secret sealed in vault"), (status = 422, description = "Vault master key missing or invalid permissions"))
)]
pub async fn upsert_vault(
    State(s): State<ApiState>,
    Json(b): Json<UpsertVault>,
) -> Result<Json<Value>, ApiError> {
    let name = b.name.trim();
    if name.is_empty() {
        return Err(ApiError::bad("secret name is required"));
    }
    if b.secret.trim().is_empty() {
        return Err(ApiError::bad("secret value is required"));
    }
    let cfg = s.config.read().await.clone();
    let mk = cfg.resolve_vault_master_key()?;
    let meta =
        store::vault::upsert_secret_with_key(&s.store, name, b.provider.trim(), &b.secret, &mk)
            .await?;
    Ok(Json(json!({ "entry": meta })))
}

#[utoipa::path(
    delete,
    path = "/api/v1/vault/{name}",
    tag = "vault",
    params(("name" = String, Path, description = "Vault entry name")),
    responses((status = 200, description = "Vault entry deleted"))
)]
pub async fn delete_vault(
    State(s): State<ApiState>,
    Path(name): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let ok = store::vault::delete_secret(&s.store, &name).await?;
    Ok(Json(json!({ "deleted": ok })))
}

// ---------- allowlisted runtime settings ----------

#[utoipa::path(
    get,
    path = "/api/v1/settings",
    tag = "settings",
    responses((status = 200, description = "Allowlisted non-secret runtime settings"))
)]
pub async fn list_settings(State(s): State<ApiState>) -> Result<Json<Value>, ApiError> {
    let rows = store::settings::list(&s.store).await?;
    let persisted: BTreeMap<String, String> =
        rows.iter().map(|r| (r.key.clone(), r.value.clone())).collect();
    let active = s.config.read().await.allowlisted_snapshot();
    Ok(Json(json!({
        "allowlist": SETTINGS_ALLOWLIST,
        "settings": rows,
        "persisted": persisted,
        "active": active,
    })))
}

#[utoipa::path(
    put,
    path = "/api/v1/settings/{key}",
    tag = "settings",
    params(("key" = String, Path, description = "Allowlisted setting key")),
    request_body = PutSetting,
    responses((status = 200, description = "Setting updated"), (status = 400, description = "Key not allowlisted or invalid value"))
)]
pub async fn put_setting(
    State(s): State<ApiState>,
    Path(key): Path<String>,
    Json(b): Json<PutSetting>,
) -> Result<Json<Value>, ApiError> {
    let k = key.trim().to_string();
    validate_setting_write(&k, &b.value).map_err(ApiError::bad)?;
    store::settings::set(&s.store, &k, &b.value).await?;
    s.config
        .write()
        .await
        .apply_allowlisted_setting(&k, &b.value);
    Ok(Json(json!({ "ok": true, "key": k, "value": b.value })))
}

#[utoipa::path(
    delete,
    path = "/api/v1/settings/{key}",
    tag = "settings",
    params(("key" = String, Path, description = "Allowlisted setting key")),
    responses((status = 200, description = "Setting deleted and reverted to default"), (status = 400, description = "Key not allowlisted"))
)]
pub async fn delete_setting(
    State(s): State<ApiState>,
    Path(key): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let k = key.trim().to_string();
    if !is_allowed_setting_key(&k) {
        return Err(ApiError::bad(format!(
            "setting '{}' is not on the non-secret runtime allowlist",
            k
        )));
    }
    let deleted = store::settings::delete(&s.store, &k).await?;
    let defaults = EngineConfig::default();
    if let Some(def_val) = defaults.allowlisted_snapshot().get(&k) {
        s.config
            .write()
            .await
            .apply_allowlisted_setting(&k, def_val);
    }
    Ok(Json(json!({ "deleted": deleted, "key": k })))
}
