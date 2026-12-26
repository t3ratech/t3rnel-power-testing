//! `t3pt-plugin` — plugin binary supporting supervised Unix socket attachment and authenticated loopback hosting.

use std::sync::Arc;
use std::time::Duration;

use t3rnel_power_testing_core::{is_loopback_bind, EngineConfig};
use t3rnel_power_testing_host::plugin_sdk::{supervised, InProcessHost};
use t3rnel_power_testing_plugin::{
    build, dispatch_scheduled, plugin_router, serve_unix, PluginRuntime, PLUGIN_ID,
};
use t3rnel_power_testing_store::{DbConfig, Store};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info".into()),
        )
        .init();

    let engine_cfg = EngineConfig::load()?;
    let db_cfg = DbConfig::from_engine_config(&engine_cfg);
    let store = Store::connect_with_config(&db_cfg).await?;
    tracing::info!("plugin store initialized (backend={})", store.backend_label());

    if let Some(sup) = supervised::attach(PLUGIN_ID).await? {
        let rt = build(sup.host.clone(), store).await?;
        let router = plugin_router(&rt);
        let host = rt.host.clone();
        let scheduler = rt.scheduler.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(30));
            loop {
                tick.tick().await;
                if let Err(e) = dispatch_scheduled(&host, scheduler.as_ref()).await {
                    tracing::warn!("scheduled dispatch: {e}");
                }
            }
        });
        sup.serve(router).await?;
        return Ok(());
    }

    let state_dir = engine_cfg.home_dir.join("plugin-state");
    let host = Arc::new(InProcessHost::open(&state_dir)?);
    let rt: PluginRuntime<_> = build(host, store).await?;
    let sock_str = engine_cfg.plugin_socket.to_string_lossy().to_string();

    if let Ok(listen) = std::env::var("T3PT_PLUGIN_LISTEN") {
        if !listen.trim().is_empty() {
            if engine_cfg.api_token.is_none()
                && !(engine_cfg.local_only && is_loopback_bind(&listen))
            {
                return Err("refusing unauthenticated non-loopback T3PT_PLUGIN_LISTEN bind".into());
            }
            let router = plugin_router(&rt);
            let listener = tokio::net::TcpListener::bind(&listen).await?;
            tracing::info!(
                "{PLUGIN_ID} v{} listening on {listen}",
                env!("CARGO_PKG_VERSION")
            );
            axum::serve(listener, router)
                .with_graceful_shutdown(async {
                    let _ = tokio::signal::ctrl_c().await;
                })
                .await?;
            return Ok(());
        }
    }

    tracing::info!(
        "{PLUGIN_ID} v{} listening on unix socket {sock_str} (state: {})",
        env!("CARGO_PKG_VERSION"),
        state_dir.display()
    );
    serve_unix(&rt, &sock_str).await?;
    Ok(())
}
