//! Versioned REST + SSE control plane API for CLI, MCP, and console clients.

#![warn(clippy::too_many_lines)]

pub mod auth;
pub mod auto_export;
pub mod chat;
pub mod codemode;
pub mod codemode_ast;
pub mod codemode_eval;
pub mod governance;
pub mod integrations;
pub mod mcp;
pub mod mcp_dispatch;
pub mod projects;
pub mod prompts;
pub mod runs;
pub mod schedules;
pub mod state;
pub mod surfaces;
pub mod sync;
pub mod system;
pub mod tests_eval;

pub use state::{ApiError, ApiState, RunLauncher};

use axum::{
    http::Uri,
    response::{Html, IntoResponse, Response},
    routing::{delete, get, patch, post, put},
    Router,
};
use std::path::PathBuf;
use tower_http::services::ServeDir;

/// The console draws its own pages, so each of its addresses gets the same document. A missing file or API
/// route is still missing.
async fn console_page(uri: Uri, index: PathBuf) -> Response {
    let path = uri.path();
    if path.starts_with("/api/") || path.rsplit('/').next().is_some_and(|name| name.contains('.')) {
        return ApiError::not_found("page").into_response();
    }
    match tokio::fs::read_to_string(index).await {
        Ok(html) => Html(html).into_response(),
        Err(_) => ApiError::not_found("console").into_response(),
    }
}

/// Health, settings and the vault.
fn system_routes() -> Router<ApiState> {
    Router::new()
        .route("/health", get(system::health))
        .route("/version", get(system::version))
        .route("/metrics", get(system::metrics))
        .route("/openapi.json", get(system::openapi_json))
        .route("/system/probes", get(system::system_probes))
        .route("/system/doctor", get(system::system_doctor))
        .route("/vault", get(system::list_vault).post(system::upsert_vault))
        .route("/vault/{name}", delete(system::delete_vault))
        .route("/settings", get(system::list_settings))
        .route(
            "/settings/{key}",
            put(system::put_setting).delete(system::delete_setting),
        )
}

/// Projects, surfaces, personas, journeys and schedules.
fn project_routes() -> Router<ApiState> {
    Router::new()
        .route(
            "/projects",
            get(projects::list_projects).post(projects::create_project),
        )
        .route(
            "/projects/{id}",
            get(projects::get_project).patch(projects::update_project),
        )
        .route("/projects/{id}/baseline", post(projects::pin_baseline))
        .route(
            "/projects/{pid}/scope/verify",
            post(projects::verify_project_scope),
        )
        .route("/projects/{pid}/ratings", get(projects::project_ratings))
        .route(
            "/projects/{pid}/surfaces",
            get(surfaces::list_surfaces).post(surfaces::create_surface),
        )
        .route(
            "/projects/{pid}/surfaces/{sid}",
            patch(surfaces::update_surface),
        )
        .route(
            "/projects/{pid}/surfaces/{sid}/latest-summary",
            get(surfaces::latest_surface_summary),
        )
        .route(
            "/projects/{pid}/personas",
            get(surfaces::list_personas).post(surfaces::create_persona),
        )
        .route(
            "/projects/{pid}/journeys",
            get(surfaces::list_journeys).post(surfaces::create_journey),
        )
        .route("/journeys/{id}/run", post(surfaces::run_journey))
        .route(
            "/projects/{pid}/schedules",
            get(schedules::list_schedules).post(schedules::create_schedule),
        )
        .route(
            "/schedules/{id}",
            patch(schedules::update_schedule).delete(schedules::delete_schedule),
        )
}

/// Findings, claims, documents, the inbox and connectors.
fn record_routes() -> Router<ApiState> {
    Router::new()
        .route(
            "/projects/{pid}/documents",
            get(governance::list_documents).post(governance::ingest_document),
        )
        .route(
            "/documents/{id}/spans",
            get(governance::list_document_spans),
        )
        .route("/projects/{pid}/claims", get(governance::list_claims))
        .route("/projects/{pid}/findings", get(governance::list_findings).post(governance::report_finding))
        .route(
            "/findings/{id}",
            get(governance::get_finding).patch(governance::update_finding),
        )
        .route("/findings/{id}/notes", post(governance::note_finding))
        .route("/findings/{id}/waive", post(governance::waive_finding))
        .route("/findings/{id}/export", post(integrations::export_finding))
        .route(
            "/integrations",
            get(integrations::list_integrations).post(integrations::add_integration),
        )
        .route("/connectors", get(integrations::list_connectors))
        .route(
            "/claims/{id}",
            get(governance::get_claim).patch(governance::update_claim),
        )
        .route(
            "/inbox",
            get(governance::list_inbox).post(governance::ask_inbox),
        )
        .route("/inbox/{id}/answer", post(governance::answer_inbox))
        .route("/agents", get(governance::list_agents))
        .route("/knowledge", get(governance::list_knowledge))
        .route("/knowledge/search", get(governance::search_knowledge))
        .route("/knowledge/promote", post(governance::promote_knowledge))
}

/// Runs, their events and evidence.
fn run_routes() -> Router<ApiState> {
    Router::new()
        .route(
            "/projects/{pid}/runs",
            get(runs::list_runs).post(runs::create_run),
        )
        .route("/runs", get(runs::list_recent_runs))
        .route("/runs/{id}", get(runs::get_run))
        .route("/runs/{id}/state", post(runs::set_run_state))
        .route("/runs/{id}/start", post(runs::start_run))
        .route("/runs/{id}/pause", post(runs::pause_run))
        .route("/runs/{id}/resume", post(runs::resume_run))
        .route("/runs/{id}/stop", post(runs::stop_run))
        .route("/runs/{id}/steer", post(runs::steer_run))
        .route("/kill", post(runs::kill_all_runs))
        .route("/runs/{id}/events", get(runs::run_events))
        .route("/runs/{id}/events/stream", get(runs::stream_events))
        .route("/runs/{id}/tasks", get(runs::run_tasks))
        .route("/runs/{id}/findings", get(runs::run_findings))
        .route("/runs/{id}/observations", get(runs::run_observations))
        .route("/runs/{id}/gate", get(runs::run_gate))
        .route("/runs/{id}/report", get(runs::run_report))
        .route("/artefacts/{sha}", get(runs::get_artefact))
}

/// Prompts, tests, the interposer, chat, MCP, code mode and sync.
fn tool_routes() -> Router<ApiState> {
    Router::new()
        .route("/prompts", get(prompts::list_prompt_versions))
        .route("/prompts/active", get(prompts::active_prompts))
        .route("/prompts/proposals", post(prompts::propose_prompt))
        .route("/prompts/{id}/approve", post(prompts::approve_prompt))
        .route("/prompts/{id}/reject", post(prompts::reject_prompt))
        .route(
            "/tests",
            get(tests_eval::list_tests).post(tests_eval::create_test),
        )
        .route("/tests/{id}/sabotage", post(tests_eval::sabotage_test))
        .route("/eval/bugzoo", post(tests_eval::eval_bugzoo))
        .route(
            "/interposer/rules",
            get(tests_eval::list_interposer_rules).post(tests_eval::create_interposer_rule),
        )
        .route(
            "/interposer/rules/{id}",
            delete(tests_eval::delete_interposer_rule),
        )
        .route(
            "/interposer/requests",
            get(tests_eval::list_interposer_requests),
        )
        .route(
            "/chat/threads",
            get(chat::list_chat_threads).post(chat::create_chat_thread),
        )
        .route(
            "/chat/threads/{id}/messages",
            get(chat::list_chat_messages).post(chat::post_chat_message),
        )
        .route("/mcp", post(mcp::mcp_http))
        .route("/codemode/sdk", get(codemode::get_codemode_sdk))
        .route("/codemode/exec", post(codemode::exec_codemode))
        .route("/sync/status", get(sync::sync_status))
        .route("/sync/push", post(sync::sync_push))
        .route("/sync/pull", post(sync::sync_pull))
        .route("/sync/delete", post(sync::sync_delete))
}

pub fn router(state: ApiState) -> Router {
    let console_dir = state.console_dir.clone();

    let v1 = system_routes()
        .merge(project_routes())
        .merge(record_routes())
        .merge(run_routes())
        .merge(tool_routes());

    let mut app: Router<ApiState> = Router::new()
        .nest("/api/v1", v1)
        .route("/mcp", post(mcp::mcp_http))
        .route("/health", get(system::health))
        .route("/version", get(system::version))
        .route("/metrics", get(system::metrics));

    if let Some(dir) = console_dir.filter(|d| d.is_dir()) {
        let index = dir.join("index.html");
        app = app.fallback_service(ServeDir::new(dir).fallback(get(move |uri: Uri| console_page(uri, index.clone()))));
    }
    app.with_state(state.clone())
        .layer(axum::middleware::from_fn_with_state(
            state,
            auth::security_middleware,
        ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use reqwest::StatusCode;
    use serde_json::{json, Value};
    use std::sync::Arc;
    use std::time::Duration;
    use t3rnel_power_testing_bus::Bus;
    use t3rnel_power_testing_core::{EngineConfig, InboxId, ProjectId};
    use t3rnel_power_testing_host::ports::{InboxError, InboxQuestion, OperatorInbox};
    use t3rnel_power_testing_store::Store;

    struct TestInbox;

    #[async_trait]
    impl OperatorInbox for TestInbox {
        async fn ask(&self, q: InboxQuestion) -> Result<InboxId, InboxError> {
            Ok(q.id)
        }
        async fn wait_answer(
            &self,
            _id: InboxId,
            _timeout: Duration,
        ) -> Result<Option<String>, InboxError> {
            Ok(None)
        }
        async fn open(&self) -> Result<Vec<InboxQuestion>, InboxError> {
            Ok(Vec::new())
        }
    }

    async fn spawn_test_server(cfg: EngineConfig, viewer_token: Option<&str>) -> (String, ApiState) {
        let store = Store::connect_lazy("postgres://127.0.0.1:5432/t3pt").expect("lazy store");
        let bus = Bus::new(store.clone());
        let inbox: Arc<dyn OperatorInbox> = Arc::new(TestInbox);
        let state = ApiState::new(store, bus, inbox, None)
            .with_config(cfg)
            .with_viewer_token(viewer_token.map(String::from));
        let app = router(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (format!("http://{}", addr), state)
    }

    #[tokio::test]
    async fn enforces_bearer_auth_rbac_cors_and_security_headers() {
        let cfg = EngineConfig {
            api_token: Some("op-secret-token-123".into()),
            allowed_origins: vec!["http://localhost:3000".into()],
            ..Default::default()
        };

        let (base, _state) = spawn_test_server(cfg, Some("view-secret-token-456")).await;
        let client = reqwest::Client::new();

        // Public health & OpenAPI endpoints respond without auth and carry security headers.
        let version_resp = client
            .get(format!("{base}/api/v1/version"))
            .send()
            .await
            .unwrap();
        assert_eq!(version_resp.status(), StatusCode::OK);
        assert_eq!(
            version_resp
                .headers()
                .get("x-content-type-options")
                .unwrap(),
            "nosniff"
        );
        assert_eq!(version_resp.headers().get("x-frame-options").unwrap(), "DENY");

        let spec_resp = client
            .get(format!("{base}/api/v1/openapi.json"))
            .send()
            .await
            .unwrap();
        assert_eq!(spec_resp.status(), StatusCode::OK);
        let spec: Value = spec_resp.json().await.unwrap();
        assert!(spec["paths"]["/api/v1/projects"].is_object());
        assert!(spec["paths"]["/api/v1/runs/{id}/report"].is_object());

        // Missing bearer on protected API routes fails closed with 401.
        let unauth = client
            .get(format!("{base}/api/v1/projects"))
            .send()
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        // Foreign Origin fails with 403.
        let bad_origin = client
            .get(format!("{base}/api/v1/projects"))
            .header("Origin", "https://evil.example")
            .bearer_auth("op-secret-token-123")
            .send()
            .await
            .unwrap();
        assert_eq!(bad_origin.status(), StatusCode::FORBIDDEN);

        // Disallowed Host fails with 403.
        let bad_host = client
            .get(format!("{base}/api/v1/version"))
            .header("Host", "rebind.evil.example")
            .send()
            .await
            .unwrap();
        assert_eq!(bad_host.status(), StatusCode::FORBIDDEN);

        // Viewer token is forbidden from mutating requests with 403.
        let viewer_post = client
            .post(format!("{base}/api/v1/projects"))
            .bearer_auth("view-secret-token-456")
            .json(&json!({"name": "p1"}))
            .send()
            .await
            .unwrap();
        assert_eq!(viewer_post.status(), StatusCode::FORBIDDEN);

        // Disallowed setting key returns 400 before DB write.
        let bad_setting = client
            .put(format!("{base}/api/v1/settings/T3RNEL_BRIDGE_CMD"))
            .bearer_auth("op-secret-token-123")
            .json(&json!({"value": "sh -c id"}))
            .send()
            .await
            .unwrap();
        assert_eq!(bad_setting.status(), StatusCode::BAD_REQUEST);

        // Wildcard interposer rule returns 400 before DB write.
        let bad_rule = client
            .post(format!("{base}/api/v1/interposer/rules"))
            .bearer_auth("op-secret-token-123")
            .json(&json!({"host": "*"}))
            .send()
            .await
            .unwrap();
        assert_eq!(bad_rule.status(), StatusCode::BAD_REQUEST);

        // Metrics endpoint renders Prometheus counters.
        let metrics_resp = client
            .get(format!("{base}/api/v1/metrics"))
            .bearer_auth("op-secret-token-123")
            .send()
            .await
            .unwrap();
        assert_eq!(metrics_resp.status(), StatusCode::OK);
        let metrics_body = metrics_resp.text().await.unwrap();
        assert!(metrics_body.contains("t3pt_requests_total "));
        assert!(metrics_body.contains("t3pt_requests_auth_denied_total "));
        let _ = ProjectId::new();
    }

    #[test]
    fn startup_security_rejects_public_bind_without_token() {
        let mut cfg = EngineConfig {
            bind: "0.0.0.0:8080".into(),
            api_token: None,
            ..Default::default()
        };
        assert!(auth::validate_startup_security(&cfg).is_err());

        cfg.api_token = Some("strong-token".into());
        assert!(auth::validate_startup_security(&cfg).is_ok());
    }

    #[test]
    fn openapi_spec_covers_all_v1_control_plane_routes() {
        use utoipa::OpenApi;
        let doc = serde_json::to_value(system::ApiDoc::openapi()).expect("serialize openapi");
        let paths = doc["paths"].as_object().expect("openapi paths object");
        for expected in [
            "/api/v1/health",
            "/api/v1/version",
            "/api/v1/metrics",
            "/api/v1/openapi.json",
            "/api/v1/system/probes",
            "/api/v1/system/doctor",
            "/api/v1/vault",
            "/api/v1/vault/{name}",
            "/api/v1/settings",
            "/api/v1/settings/{key}",
            "/api/v1/projects",
            "/api/v1/projects/{id}",
            "/api/v1/projects/{id}/baseline",
            "/api/v1/projects/{pid}/scope/verify",
            "/api/v1/projects/{pid}/ratings",
            "/api/v1/projects/{pid}/surfaces",
            "/api/v1/projects/{pid}/surfaces/{sid}",
            "/api/v1/projects/{pid}/surfaces/{sid}/latest-summary",
            "/api/v1/projects/{pid}/personas",
            "/api/v1/projects/{pid}/journeys",
            "/api/v1/journeys/{id}/run",
            "/api/v1/projects/{pid}/schedules",
            "/api/v1/schedules/{id}",
            "/api/v1/projects/{pid}/documents",
            "/api/v1/documents/{id}/spans",
            "/api/v1/projects/{pid}/claims",
            "/api/v1/projects/{pid}/findings",
            "/api/v1/projects/{pid}/runs",
            "/api/v1/runs",
            "/api/v1/runs/{id}",
            "/api/v1/runs/{id}/state",
            "/api/v1/runs/{id}/start",
            "/api/v1/runs/{id}/pause",
            "/api/v1/runs/{id}/resume",
            "/api/v1/runs/{id}/stop",
            "/api/v1/runs/{id}/steer",
            "/api/v1/kill",
            "/api/v1/runs/{id}/events",
            "/api/v1/runs/{id}/events/stream",
            "/api/v1/runs/{id}/tasks",
            "/api/v1/runs/{id}/findings",
            "/api/v1/runs/{id}/observations",
            "/api/v1/runs/{id}/gate",
            "/api/v1/runs/{id}/report",
            "/api/v1/artefacts/{sha}",
            "/api/v1/findings/{id}",
            "/api/v1/findings/{id}/notes",
            "/api/v1/findings/{id}/waive",
            "/api/v1/claims/{id}",
            "/api/v1/inbox",
            "/api/v1/inbox/{id}/answer",
            "/api/v1/agents",
            "/api/v1/knowledge",
            "/api/v1/knowledge/search",
            "/api/v1/knowledge/promote",
            "/api/v1/prompts",
            "/api/v1/prompts/active",
            "/api/v1/prompts/proposals",
            "/api/v1/prompts/{id}/approve",
            "/api/v1/prompts/{id}/reject",
            "/api/v1/tests",
            "/api/v1/tests/{id}/sabotage",
            "/api/v1/eval/bugzoo",
            "/api/v1/interposer/rules",
            "/api/v1/interposer/rules/{id}",
            "/api/v1/interposer/requests",
            "/api/v1/chat/threads",
            "/api/v1/chat/threads/{id}/messages",
            "/api/v1/mcp",
            "/api/v1/codemode/sdk",
            "/api/v1/codemode/exec",
            "/api/v1/sync/status",
            "/api/v1/sync/push",
            "/api/v1/sync/pull",
            "/api/v1/sync/delete",
        ] {
            assert!(
                paths.contains_key(expected),
                "OpenAPI missing mounted route {}",
                expected
            );
        }
    }

    #[tokio::test]
    async fn hosted_mcp_codemode_steer_and_sync_routes_work_end_to_end() {
        let tmp = std::env::temp_dir().join(format!("t3pt-api-{}", uuid::Uuid::now_v7()));
        let cfg = EngineConfig {
            home_dir: tmp.clone(),
            api_token: Some("op-secret-token-123".into()),
            ..Default::default()
        };
        let (base, _state) = spawn_test_server(cfg, Some("view-secret-token-456")).await;
        let client = reqwest::Client::new();

        // Hosted POST /mcp lists operator tools and invokes read-only tool cleanly.
        let mcp_call = client
            .post(format!("{base}/mcp"))
            .bearer_auth("view-secret-token-456")
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": "t3pt_version", "arguments": {} }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(mcp_call.status(), StatusCode::OK);
        let mcp_json: Value = mcp_call.json().await.unwrap();
        assert_eq!(mcp_json["result"]["structuredContent"]["api_version"], "v1");

        // Hosted POST /api/v1/codemode/exec executes read scripts as viewer and blocks mutations.
        let cm_read = client
            .post(format!("{base}/api/v1/codemode/exec"))
            .bearer_auth("view-secret-token-456")
            .json(&json!({
                "script": "const v = await t3pt.version({}); return { api: v.api_version };",
                "params": {}
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(cm_read.status(), StatusCode::OK);
        let cm_val: Value = cm_read.json().await.unwrap();
        assert_eq!(cm_val["result"]["api"], "v1");

        let cm_write = client
            .post(format!("{base}/api/v1/codemode/exec"))
            .bearer_auth("view-secret-token-456")
            .json(&json!({ "script": "return await t3pt.createProject({ name: 'x' });" }))
            .send()
            .await
            .unwrap();
        assert_eq!(cm_write.status(), StatusCode::FORBIDDEN);

        // Steer validates empty messages before hitting the database.
        let bad_steer = client
            .post(format!("{base}/api/v1/runs/{}/steer", t3rnel_power_testing_core::RunId::new()))
            .bearer_auth("op-secret-token-123")
            .json(&json!({ "message": "   " }))
            .send()
            .await
            .unwrap();
        assert_eq!(bad_steer.status(), StatusCode::BAD_REQUEST);

        // Sync says where it would go, and refuses an unclear delete before touching anything.
        let status_resp = client
            .get(format!("{base}/api/v1/sync/status"))
            .bearer_auth("op-secret-token-123")
            .send()
            .await
            .unwrap();
        assert_eq!(status_resp.status(), StatusCode::OK);
        let status_json: Value = status_resp.json().await.unwrap();
        assert_eq!(status_json["cloud_url"], t3rnel_power_testing_core::config::DEFAULT_SYNC_URL);

        let del_resp = client
            .post(format!("{base}/api/v1/sync/delete"))
            .bearer_auth("op-secret-token-123")
            .json(&json!({ "project_id": t3rnel_power_testing_core::ProjectId::new(), "filter": { "kind": "all" } }))
            .send()
            .await
            .unwrap();
        assert_eq!(del_resp.status(), StatusCode::BAD_REQUEST);
        let _ = std::fs::remove_dir_all(tmp);
    }

    #[tokio::test]
    async fn the_console_works_on_any_port_and_only_from_its_own_origin() {
        let dir = std::env::temp_dir().join(format!("t3pt-console-{}", t3rnel_power_testing_core::RunId::new()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("index.html"), "<title>console</title>").unwrap();
        std::fs::write(dir.join("theme.js"), "1").unwrap();
        let cfg = EngineConfig {
            api_token: Some("op-secret-token-123".into()),
            console_dir: Some(dir.clone()),
            ..Default::default()
        };
        let (base, _state) = spawn_test_server(cfg, None).await;
        let client = reqwest::Client::new();
        for (path, status, body) in [
            ("/", 200, "console"),
            ("/findings", 200, "console"),
            ("/theme.js", 200, "1"),
            ("/assets/gone.js", 404, "not found"),
            ("/api/v1/nothing-here", 404, ""),
        ] {
            let resp = client.get(format!("{base}{path}")).bearer_auth("op-secret-token-123").send().await.unwrap();
            assert_eq!(resp.status().as_u16(), status, "{path}");
            assert_eq!(resp.headers()["x-frame-options"], "DENY", "{path}");
            let text = resp.text().await.unwrap();
            assert!(text.contains(body) && (status == 200 || !text.contains("<title>")), "{path}: {text}");
        }

        // An unclear delete gets as far as being read, so 400 means the origin was accepted.
        let act = |origin: String| {
            client
                .post(format!("{base}/api/v1/sync/delete"))
                .bearer_auth("op-secret-token-123")
                .header("origin", origin)
                .json(&json!({ "project_id": "x", "filter": {} }))
                .send()
        };
        assert_eq!(act(base.clone()).await.unwrap().status(), StatusCode::BAD_REQUEST);
        for other in ["http://127.0.0.1:1", "https://evil.example", "null"] {
            assert_eq!(act(other.into()).await.unwrap().status(), StatusCode::FORBIDDEN, "{other}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn api_error_maps_expected_http_statuses() {
        use axum::response::IntoResponse;
        assert_eq!(
            ApiError::bad("invalid").into_response().status(),
            axum::http::StatusCode::BAD_REQUEST
        );
        assert_eq!(
            ApiError::unauthorized("missing").into_response().status(),
            axum::http::StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            ApiError::forbidden("denied").into_response().status(),
            axum::http::StatusCode::FORBIDDEN
        );
        assert_eq!(
            ApiError::not_found("run").into_response().status(),
            axum::http::StatusCode::NOT_FOUND
        );
        assert_eq!(
            ApiError::conflict("dup").into_response().status(),
            axum::http::StatusCode::CONFLICT
        );
        assert_eq!(
            ApiError::unprocessable("key").into_response().status(),
            axum::http::StatusCode::UNPROCESSABLE_ENTITY
        );
        assert_eq!(
            ApiError::too_many_requests("slow").into_response().status(),
            axum::http::StatusCode::TOO_MANY_REQUESTS
        );
    }
}
