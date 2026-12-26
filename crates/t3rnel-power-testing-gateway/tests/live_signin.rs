//! Live check of terms walls and persona sign-in against a real deployment through the
//! session bridge (headed). Ignored by default; run with:
//!   T3PT_LIVE_BASE=https://host/ T3PT_SECRET_PERSONA_<NAME>='{"email":..,"password":..,
//!   "host":..,"login_url":..}' cargo test -p t3rnel-power-testing-gateway --test live_signin -- --ignored --nocapture
//! Each case is `T3PT_LIVE_CASES=surface_path=vault_entry,...`. Prints no secret.

use std::sync::Arc;
use t3rnel_power_testing_core::*;
use t3rnel_power_testing_drivers::session_bridge::{BridgeSpec, SessionBridgeDriver};
use t3rnel_power_testing_gateway::*;

#[tokio::test]
#[ignore = "drives a live deployment"]
async fn live_walls_and_persona_sign_in() {
    let base = std::env::var("T3PT_LIVE_BASE").expect("T3PT_LIVE_BASE");
    let cases = std::env::var("T3PT_LIVE_CASES").expect("T3PT_LIVE_CASES");
    let policy = GatewayPolicy::baseline(vec![format!("{}*", base)], vec![]);
    let gw = Arc::new(Gateway::new(CompiledPolicy::compile(policy), Arc::new(EnvBroker::new())));
    let mut failures = Vec::new();
    for case in cases.split(',') {
        let (path, entry) = case.split_once('=').expect("path=entry");
        let url = format!("{}{}", base, path.trim_start_matches('/'));
        let surface = Surface {
            id: SurfaceId::new(),
            project_id: ProjectId::new(),
            kind: SurfaceKind::WebConsumer,
            name: path.into(),
            base: Some(url.clone()),
            package: None,
            driver: None,
            proxy_of: None,
            proxy: false,
            env: EnvironmentTag::Staging,
            created_at: chrono::Utc::now(),
        };
        let spec = SessionSpec {
            profile: format!("live-signin-{}", SurfaceId::new()),
            start_url: Some(url.clone()),
            headed: true,
            ..Default::default()
        };
        let drv = Box::new(SessionBridgeDriver::new(BridgeSpec::default()));
        let h = GatewayDriverHandle::open(gw.clone(), &surface, RunId::new(), AgentRole::Actor, drv, spec)
            .await
            .expect("open bridge");
        let nav = h.act(AgentRole::Actor, DriverAction::Navigate { url: url.clone() }).await;
        println!("== {path} navigate: {:?}", nav.as_ref().map(|r| &r.notes));
        let r = h.ensure_persona(AgentRole::Actor, Some(entry)).await;
        println!("== {path} as {entry}: {}", serde_json::to_string_pretty(&r).unwrap());
        if r.as_ref().and_then(|v| v["sign_in"]["ok"].as_bool()) != Some(true) {
            failures.push(format!("{path} as {entry}"));
        }
        let _ = h.close().await;
    }
    assert!(failures.is_empty(), "sign-in failed: {failures:?}");
}
