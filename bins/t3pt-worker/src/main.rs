//! t3pt-worker — standalone A2A task worker and conductor runner.

use anyhow::Result;
use clap::Parser;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use t3rnel_power_testing_a2a::{A2aState, AgentCard};
use t3rnel_power_testing_bus::Bus;
use t3rnel_power_testing_conductor::{
    register_all_agents, run_loop_until, worker_loop, RunDeps, WorkerContext,
};
use t3rnel_power_testing_core::*;
use t3rnel_power_testing_host::{ports::OperatorInbox, resolve_llm, tier0::DbInbox};
use t3rnel_power_testing_scoring::GateThresholds;
use t3rnel_power_testing_store::{self as store, DbBackendKind, DbConfig, Store};

#[derive(Parser)]
#[command(name = "t3pt-worker", about = "T3rnel Power Testing task worker")]
struct Args {
    /// Postgres or Neon database URL.
    #[arg(long, env = "DATABASE_URL")]
    database_url: Option<String>,
    /// Unpooled Postgres/Neon URL for migrations.
    #[arg(long, env = "DATABASE_URL_UNPOOLED")]
    unpooled_url: Option<String>,
    /// Database backend: auto | neon | postgres.
    #[arg(long, env = "T3PT_DB_BACKEND", default_value = "auto")]
    db_backend: String,
    /// Worker identity for leases and status reporting.
    #[arg(long, env = "T3PT_WORKER_ID", default_value = "worker-1")]
    worker_id: String,
    /// Drive the conductor run loop for this run ID, then exit.
    #[arg(long)]
    run: Option<String>,
    /// Task poll interval seconds.
    #[arg(long, default_value_t = 2)]
    poll_secs: u64,
    /// Content-addressed artefact store directory (overrides config.toml).
    #[arg(long)]
    artefact_dir: Option<PathBuf>,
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
    if let Some(dir) = args.artefact_dir.clone() {
        cfg.artefact_dir = dir;
    }

    let mut db_cfg = DbConfig::from_engine_config(&cfg);
    db_cfg.backend = DbBackendKind::parse(&args.db_backend)?;

    let store = Store::connect_with_config(&db_cfg)
        .await?
        .with_artefact_dir(&cfg.artefact_dir);
    tracing::info!(
        "worker {} connected to {} store (pooled={})",
        args.worker_id,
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

    register_all_agents(&store, None).await?;

    let bus = Bus::new(store.clone());
    let inbox: Arc<dyn OperatorInbox> = Arc::new(DbInbox {
        store: store.clone(),
    });
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);

    let tx_signal = shutdown_tx.clone();
    tokio::spawn(async move {
        wait_for_signal().await;
        let _ = tx_signal.send(true);
    });

    if let Some(run_id_str) = &args.run {
        let run_id = RunId::parse(run_id_str)?;
        let run = store::runs::get(&store, run_id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("run not found"))?;
        let a2a = Arc::new(A2aState {
            store: store.clone(),
            bus: bus.clone(),
            card: AgentCard::for_role(AgentRole::Conductor, "t3pt-conductor", "Conductor", vec![]),
            role: AgentRole::Conductor,
            dispatcher: Default::default(),
        });
        let deps = RunDeps {
            store,
            bus,
            a2a,
            gate: GateThresholds::default(),
            max_cycles: run.max_cycles.max(1) as u32,
            cycle_pause_ms: 500,
        };
        tracing::info!("driving run {} ({} cycles max)", run_id, deps.max_cycles);
        run_loop_until(run_id, run.project_id, &deps, Some(shutdown_rx)).await?;
        return Ok(());
    }

    let ctx = Arc::new(WorkerContext::new(
        store,
        bus,
        cfg,
        inbox,
        args.worker_id.clone(),
    ));
    worker_loop(ctx, Duration::from_secs(args.poll_secs.max(1)), shutdown_rx).await;
    Ok(())
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_worker_cli_flags_and_validates_backend() {
        let args = Args::try_parse_from([
            "t3pt-worker",
            "--worker-id",
            "worker-eu-1",
            "--db-backend",
            "postgres",
            "--poll-secs",
            "5",
        ])
        .expect("parse worker args");
        assert_eq!(args.worker_id, "worker-eu-1");
        assert_eq!(args.poll_secs, 5);
        assert!(DbBackendKind::parse(&args.db_backend).is_ok());
        assert!(DbBackendKind::parse("auto").is_ok());
        assert!(DbBackendKind::parse("neon").is_ok());
        assert!(DbBackendKind::parse("sqlite").is_err());
    }
}
