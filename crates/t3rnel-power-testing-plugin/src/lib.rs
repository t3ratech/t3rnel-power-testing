//! Plugin hosting runtime adapting `HostServices` to the power-testing REST/SSE API.

use anyhow::Result;
use axum::{
    routing::{get, post},
    Json, Router,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::Arc;
use t3rnel_power_testing_api::{router, ApiState};
use t3rnel_power_testing_bus::Bus;
use t3rnel_power_testing_host::plugin::{
    PluginBroker, PluginInbox, PluginKnowledgeSink, PluginScheduler,
};
use t3rnel_power_testing_host::plugin_sdk::wire::{
    BriefingReport, PluginIdentity, StatusLevel, StatusReport,
};
use t3rnel_power_testing_host::plugin_sdk::HostServices;
use t3rnel_power_testing_store::Store;

/// Canonical plugin identifier declared in `manifest.yaml`.
pub const PLUGIN_ID: &str = "zw.co.t3rnel.plugin.power-testing";

pub struct PluginRuntime<H: HostServices> {
    pub host: Arc<H>,
    pub broker: Arc<PluginBroker<H>>,
    pub inbox: Arc<PluginInbox<H>>,
    pub scheduler: Arc<PluginScheduler<H>>,
    pub knowledge: Arc<PluginKnowledgeSink<H>>,
    pub api: ApiState,
    pub store: Store,
    pub bus: Bus,
}

pub async fn build<H: HostServices>(host: Arc<H>, store: Store) -> Result<PluginRuntime<H>> {
    let bus = Bus::new(store.clone());

    let broker = Arc::new(PluginBroker::new(host.clone()));
    let inbox = Arc::new(PluginInbox::new(host.clone()));
    let scheduler = Arc::new(PluginScheduler::new(host.clone()));
    let knowledge = Arc::new(PluginKnowledgeSink::new(host.clone()));

    let api = ApiState::new(store.clone(), bus.clone(), inbox.clone(), None);

    Ok(PluginRuntime {
        host,
        broker,
        inbox,
        scheduler,
        knowledge,
        api,
        store,
        bus,
    })
}

pub async fn serve_unix<H: HostServices>(rt: &PluginRuntime<H>, socket_path: &str) -> Result<()> {
    let _ = std::fs::remove_file(socket_path);
    let listener = tokio::net::UnixListener::bind(socket_path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(socket_path, std::fs::Permissions::from_mode(0o600));
    }
    tracing::info!("power-testing plugin API on {}", socket_path);
    axum::serve(listener, router(rt.api.clone())).await?;
    Ok(())
}

pub async fn dispatch_scheduled<H: HostServices>(
    host: &Arc<H>,
    scheduler: &PluginScheduler<H>,
) -> Result<usize> {
    let now = chrono::Utc::now().timestamp().max(0) as u64;
    let due = host
        .schedule_due(now)
        .await
        .map_err(|e| anyhow::anyhow!("schedule_due: {e:?}"))?;
    let mut fired = 0usize;
    for job in due {
        if !job.enabled {
            continue;
        }
        if let Some(task) = scheduler.take(&job.id).await {
            tracing::info!("firing scheduled job {} callback={}", job.id, job.callback);
            let _ = host
                .audit(
                    "scheduled_fire",
                    &json!({"job": job.id, "kind": task.kind}).to_string(),
                )
                .await;
            fired += 1;
        }
    }
    Ok(fired)
}

fn identity() -> PluginIdentity {
    PluginIdentity {
        id: PLUGIN_ID.to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
    }
}

pub fn plugin_router<H: HostServices>(rt: &PluginRuntime<H>) -> Router {
    let api = router(rt.api.clone());

    let scheduler = rt.scheduler.clone();
    let host = rt.host.clone();
    let store = rt.store.clone();

    let tick_router = {
        let scheduler = scheduler.clone();
        let host = host.clone();
        Router::new().route(
            "/plugin/tick",
            post(move |Json(body): Json<Value>| {
                let scheduler = scheduler.clone();
                let host = host.clone();
                async move {
                    let job_id = body
                        .get("job_id")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    if job_id.is_empty() {
                        return Json(json!({ "ok": false, "error": "job_id required" }));
                    }
                    if let Some(task) = scheduler.take(&job_id).await {
                        let _ = host
                            .audit(
                                "scheduled_tick",
                                &json!({"job": job_id, "kind": task.kind}).to_string(),
                            )
                            .await;
                        Json(json!({ "ok": true, "kind": task.kind }))
                    } else {
                        Json(json!({
                            "ok": false,
                            "error": format!("no task registered for job {job_id}")
                        }))
                    }
                }
            }),
        )
    };

    let report_router = {
        let store = store.clone();
        Router::new()
            .route(
                "/plugin/briefing",
                get({
                    let store = store.clone();
                    move || {
                        let store = store.clone();
                        async move {
                            let projects = t3rnel_power_testing_store::projects::list(&store)
                                .await
                                .map(|v| v.len())
                                .unwrap_or(0);
                            let report = BriefingReport {
                                plugin: identity(),
                                level: StatusLevel::Ok,
                                headline: format!(
                                    "Power-testing service active — {projects} project(s) known"
                                ),
                                items: vec![],
                                actions: vec![],
                                metrics: BTreeMap::from([(
                                    "projects".to_string(),
                                    projects.to_string(),
                                )]),
                            };
                            Json(json!({ "ok": true, "report": report }))
                        }
                    }
                }),
            )
            .route(
                "/plugin/status",
                get(move || {
                    let store = store.clone();
                    async move {
                        let projects = t3rnel_power_testing_store::projects::list(&store)
                            .await
                            .map(|v| v.len())
                            .unwrap_or(0);
                        let report = StatusReport {
                            plugin: identity(),
                            level: StatusLevel::Ok,
                            headline: format!(
                                "power-testing API serving ({} backend)",
                                store.backend_label()
                            ),
                            metrics: BTreeMap::from([(
                                "projects".to_string(),
                                projects.to_string(),
                            )]),
                            detail: String::new(),
                        };
                        Json(json!({ "ok": true, "report": report }))
                    }
                }),
            )
    };

    api.merge(tick_router).merge(report_router).route(
        "/healthz",
        get(|| async { Json(json!({ "status": "ok", "plugin": PLUGIN_ID })) }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use t3rnel_power_testing_host::ports::{ScheduledTask, Scheduler};
    use t3rnel_power_testing_host::plugin_sdk::InProcessHost;

    #[tokio::test]
    async fn plugin_router_handles_health_briefing_status_and_scheduled_tick() {
        let dir = tempfile::tempdir().expect("tempdir");
        let host = Arc::new(InProcessHost::open(dir.path()).expect("host"));
        let store = Store::connect_lazy("postgres://127.0.0.1:5432/t3pt").expect("lazy store");
        let rt = build(host.clone(), store).await.expect("build runtime");

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = plugin_router(&rt);
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let base = format!("http://{addr}");
        let client = reqwest::Client::new();

        let hz: Value = client
            .get(format!("{base}/healthz"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(hz["status"], "ok");
        assert_eq!(hz["plugin"], PLUGIN_ID);

        let briefing: Value = client
            .get(format!("{base}/plugin/briefing"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(briefing["ok"], true);
        assert_eq!(briefing["report"]["plugin"]["id"], PLUGIN_ID);

        let status: Value = client
            .get(format!("{base}/plugin/status"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(status["ok"], true);
        assert_eq!(status["report"]["level"], "ok");

        // Register an interval task and invoke /plugin/tick with the id it was given.
        let job_id = rt
            .scheduler
            .schedule_interval(
                std::time::Duration::from_secs(3600),
                ScheduledTask {
                    kind: "full_scan".into(),
                    payload: json!({}),
                },
            )
            .await
            .expect("register scheduled task");

        let tick: Value = client
            .post(format!("{base}/plugin/tick"))
            .json(&json!({ "job_id": job_id }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(tick["ok"], true);
        assert_eq!(tick["kind"], "full_scan");

        let missing: Value = client
            .post(format!("{base}/plugin/tick"))
            .json(&json!({ "job_id": "never-registered" }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(missing["ok"], false);

        let audit_log = std::fs::read_to_string(dir.path().join("audit.jsonl")).unwrap();
        assert!(audit_log.contains("scheduled_tick"));
        assert!(audit_log.contains(job_id.as_str()));
    }
}
