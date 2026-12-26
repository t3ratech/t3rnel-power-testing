//! t3pt-server — T3rnel Power Testing API, A2A server, scheduler, and embedded worker.

use anyhow::Result;
use clap::Parser;
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use t3rnel_power_testing_a2a::{A2aState, AgentCard};
use t3rnel_power_testing_agent::role_card;
use t3rnel_power_testing_api::{router as api_router, ApiState, RunLauncher};
use t3rnel_power_testing_bus::Bus;
use t3rnel_power_testing_conductor::{
    register_all_agents, run_loop_until, scheduler_loop, worker_loop, ActiveRuns, RunDeps,
    ScheduleRunStarter,
    WorkerContext,
};
use t3rnel_power_testing_core::*;
use t3rnel_power_testing_host::{ports::OperatorInbox, resolve_llm, tier0::DbInbox};
use t3rnel_power_testing_scoring::GateThresholds;
use t3rnel_power_testing_store::{self as store, DbBackendKind, DbConfig, Store};

#[derive(Parser)]
#[command(name = "t3pt-server", about = "T3rnel Power Testing API & A2A server")]
struct Args {
    /// Postgres or Neon database URL.
    #[arg(long, env = "DATABASE_URL")]
    database_url: Option<String>,
    /// Unpooled Postgres/Neon connection URL used specifically for schema migrations.
    #[arg(long, env = "DATABASE_URL_UNPOOLED")]
    unpooled_url: Option<String>,
    /// Database backend selection: auto | neon | postgres.
    #[arg(long, env = "T3PT_DB_BACKEND", default_value = "auto")]
    db_backend: String,
    /// Listen address (overrides config.toml).
    #[arg(long)]
    bind: Option<String>,
    /// Content-addressed artefact store directory (overrides config.toml).
    #[arg(long)]
    artefact_dir: Option<PathBuf>,
    /// Optional built console static assets directory (overrides config.toml).
    #[arg(long)]
    console_dir: Option<PathBuf>,
    /// Enable or disable the embedded task worker inside the server process.
    #[arg(long)]
    embedded_worker: Option<bool>,
}

struct ServerRunLauncher {
    store: Store,
    bus: Bus,
    a2a: Arc<A2aState>,
    shutdown: tokio::sync::watch::Receiver<bool>,
    active: Arc<ActiveRuns>,
}

#[async_trait::async_trait]
impl RunLauncher for ServerRunLauncher {
    async fn launch(&self, run_id: RunId, project_id: ProjectId) -> Result<()> {
        let run = store::runs::get(&self.store, run_id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("run not found"))?;
        let store = self.store.clone();
        let bus = self.bus.clone();
        let a2a = self.a2a.clone();
        let max_cycles = run.max_cycles.max(1) as u32;
        let shutdown = self.shutdown.clone();
        let Some(guard) = self.active.try_claim(run_id) else {
            tracing::info!("run {} already has a loop in this server", run_id);
            return Ok(());
        };

        tokio::spawn(async move {
            let _guard = guard;
            let deps = RunDeps {
                store: store.clone(),
                bus: bus.clone(),
                a2a,
                gate: GateThresholds::default(),
                max_cycles,
                cycle_pause_ms: 500,
            };
            if let Err(e) = run_loop_until(run_id, project_id, &deps, Some(shutdown)).await {
                tracing::error!("conductor run {} failed: {}", run_id, e);
                if let Err(se) = store::runs::set_state(&store, run_id, RunState::Failed, None).await {
                    tracing::error!("failed persisting RunState::Failed for {}: {}", run_id, se);
                }
                if let Err(be) = bus
                    .emit(
                        run_id,
                        0,
                        EventKind::RunFailed,
                        AgentRole::Conductor,
                        json!({"error": e.to_string()}),
                    )
                    .await
                {
                    tracing::error!("failed emitting RunFailed for {}: {}", run_id, be);
                }
            }
        });
        Ok(())
    }
}

#[async_trait::async_trait]
impl ScheduleRunStarter for ServerRunLauncher {
    async fn start_scheduled_run(&self, run_id: RunId, project_id: ProjectId) -> Result<()> {
        self.launch(run_id, project_id).await
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,t3rnel_power_testing=debug".into()),
        )
        .init();

    let args = Args::parse();
    let mut cfg = EngineConfig::load()?;
    if let Some(url) = args.database_url.as_ref().filter(|s| !s.trim().is_empty()) {
        cfg.database_url = Some(url.clone());
    }
    if let Some(unpooled) = args.unpooled_url.as_ref().filter(|s| !s.trim().is_empty()) {
        cfg.database_unpooled_url = Some(unpooled.clone());
    }
    if let Some(bind) = args.bind.as_ref().filter(|s| !s.trim().is_empty()) {
        cfg.bind = bind.clone();
    }
    if let Some(dir) = args.artefact_dir.clone() {
        cfg.artefact_dir = dir;
    }
    if let Some(dir) = args.console_dir.clone() {
        cfg.console_dir = Some(dir);
    }
    if let Some(ew) = args.embedded_worker {
        cfg.embedded_worker = ew;
    }

    t3rnel_power_testing_api::auth::validate_startup_security(&cfg)
        .map_err(anyhow::Error::msg)?;

    let mut db_cfg = DbConfig::from_engine_config(&cfg);
    db_cfg.backend = DbBackendKind::parse(&args.db_backend)?;

    let store = Store::connect_with_config(&db_cfg)
        .await?
        .with_artefact_dir(&cfg.artefact_dir);
    tracing::info!(
        "store connected (backend={}, pooled={})",
        store.backend_label(),
        store.pooled
    );

    match store::settings::load_allowlisted_into(&store, &mut cfg).await {
        Ok(n) if n > 0 => tracing::info!("loaded {} allowlisted setting overrides", n),
        Ok(_) => {}
        Err(e) => tracing::warn!("settings load failed: {}", e),
    }

    if cfg.host_tier == HostTier::Tier1 {
        resolve_llm(&cfg, &store).await?;
        tracing::info!("tier 1 LLM gateway verified");
    } else if let Err(e) = resolve_llm(&cfg, &store).await {
        tracing::warn!("LLM not yet configured ({}); deterministic tasks ready", e);
    }

    register_all_agents(&store, Some("/a2a")).await?;

    let bus = Bus::new(store.clone());
    let inbox: Arc<dyn OperatorInbox> = Arc::new(DbInbox {
        store: store.clone(),
    });
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);

    let conductor_a2a = Arc::new(A2aState {
        store: store.clone(),
        bus: bus.clone(),
        card: AgentCard::for_role(
            AgentRole::Conductor,
            "t3pt-conductor",
            "T3rnel Power Testing conductor agent",
            vec![],
        ),
        role: AgentRole::Conductor,
        dispatcher: Default::default(),
    });

    let launcher = Arc::new(ServerRunLauncher {
        store: store.clone(),
        bus: bus.clone(),
        a2a: conductor_a2a.clone(),
        shutdown: shutdown_rx.clone(),
        active: Arc::new(ActiveRuns::default()),
    });

    // Run loops live in this process: a restart orphans every running run, so pick
    // them back up (each resumes at the cycle it was in).
    match store::runs::list_recent(&store, 200).await {
        Ok(runs) => {
            for r in runs
                .iter()
                .filter(|r| matches!(r.state_enum(), RunState::Running | RunState::Paused))
            {
                tracing::info!("resuming run {} at cycle {}", r.id, r.cycle);
                if let Err(e) = launcher.launch(r.id, r.project_id).await {
                    tracing::warn!("resuming run {}: {}", r.id, e);
                }
            }
        }
        Err(e) => tracing::warn!("listing runs to resume: {}", e),
    }

    let mut bg_handles = Vec::new();
    if cfg.embedded_worker {
        let worker_ctx = Arc::new(WorkerContext::new(
            store.clone(),
            bus.clone(),
            cfg.clone(),
            inbox.clone(),
            "embedded-1",
        ));
        let w_rx = shutdown_rx.clone();
        bg_handles.push(tokio::spawn(async move {
            worker_loop(worker_ctx, Duration::from_millis(1500), w_rx).await;
        }));
    }

    let sched_store = store.clone();
    let sched_starter: Arc<dyn ScheduleRunStarter> = launcher.clone();
    let sched_rx = shutdown_rx.clone();
    bg_handles.push(tokio::spawn(async move {
        scheduler_loop(sched_store, sched_starter, Duration::from_secs(15), sched_rx).await;
    }));

    let launcher_trait: Arc<dyn RunLauncher> = launcher;
    let viewer_token = std::env::var("T3PT_VIEWER_TOKEN").ok();
    let api = ApiState::new(store.clone(), bus.clone(), inbox, Some(conductor_a2a))
        .with_config(cfg.clone())
        .with_viewer_token(viewer_token)
        .with_launcher(launcher_trait);
    // Reproduced and confirmed findings reach every configured T3rnel Connectors platform on their own
    // (setting `integrations.auto_export` = `off` stops it).
    t3rnel_power_testing_api::auto_export::spawn(store.clone(), shutdown_rx.clone());

    if !cfg.local_only && cfg.api_token.is_none() {
        let token_path = cfg.home_dir.join("session.token");
        persist_session_token(&token_path, &api.operator_token)?;
        tracing::info!(
            "API bearer auth active (ephemeral session token written with mode 0600 to {})",
            token_path.display()
        );
    } else if cfg.api_token.is_some() {
        tracing::info!("API bearer auth active (using configured T3PT_API_TOKEN)");
    } else {
        tracing::info!("API running in local_only loopback mode");
    }

    let a2a_bearer = if cfg.local_only {
        None
    } else {
        Some((*api.operator_token).clone())
    };
    let mut app = api_router(api);
    for role in AgentRole::all() {
        let card = role_card(*role);
        let state = Arc::new(A2aState {
            store: store.clone(),
            bus: bus.clone(),
            card: AgentCard::for_role(
                *role,
                &format!("t3pt-{}", role.as_str()),
                card.summary,
                vec![],
            ),
            role: *role,
            dispatcher: Default::default(),
        });
        app = app.nest(
            &format!("/a2a/{}", role.as_str()),
            t3rnel_power_testing_a2a::router_with_bearer(state, a2a_bearer.clone()),
        );
    }

    let listener = tokio::net::TcpListener::bind(&cfg.bind).await?;
    tracing::info!("t3pt-server listening on http://{}", cfg.bind);

    let mut srv_rx = shutdown_rx.clone();
    let tx_signal = shutdown_tx.clone();
    tokio::spawn(async move {
        wait_for_signal().await;
        let _ = tx_signal.send(true);
        // Graceful shutdown waits for open connections (SSE watchers never close) and
        // for in-flight agent work; bound it so a stop always stops.
        tokio::time::sleep(SHUTDOWN_GRACE).await;
        tracing::warn!("shutdown grace of {:?} elapsed; exiting with work still open", SHUTDOWN_GRACE);
        std::process::exit(0);
    });

    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            while !*srv_rx.borrow() {
                if srv_rx.changed().await.is_err() {
                    break;
                }
            }
        })
        .await?;

    let _ = shutdown_tx.send(true);
    for handle in bg_handles {
        let _ = handle.await;
    }
    tracing::info!("t3pt-server exited cleanly");
    Ok(())
}

/// How long a stop signal waits for a clean exit before the process exits anyway.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(30);

async fn wait_for_signal() {
    #[cfg(unix)]
    {
        let mut sigterm =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                .expect("install SIGTERM handler");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = sigterm.recv() => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

fn persist_session_token(path: &std::path::Path, token: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true).mode(0o600);
        let mut f = opts.open(path)?;
        f.write_all(token.as_bytes())?;
    }
    #[cfg(not(unix))]
    {
        std::fs::write(path, token)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_server_cli_flags_and_defaults() {
        let args = Args::try_parse_from([
            "t3pt-server",
            "--bind",
            "127.0.0.1:9090",
            "--db-backend",
            "neon",
            "--embedded-worker",
            "false",
        ])
        .expect("parse args");
        assert_eq!(args.bind.as_deref(), Some("127.0.0.1:9090"));
        assert_eq!(args.db_backend, "neon");
        assert_eq!(args.embedded_worker, Some(false));
    }

    #[test]
    fn persist_session_token_writes_content_with_private_permissions() {
        let dir = std::env::temp_dir().join(format!("t3pt-srv-test-{}", ProjectId::new()));
        let path = dir.join("session.token");
        persist_session_token(&path, "secret-token-value").expect("persist token");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "secret-token-value");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
