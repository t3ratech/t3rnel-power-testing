//! Shows what the tester sees on one page and what the fixed checks say about it, without an AI model.
//!
//! Start Chrome with `--remote-debugging-port`, then:
//! `CDP_PORT=9222 cargo run -p t3rnel-power-testing-conductor --example observe -- <url> [--do <action json>]...`
//! Each `--do` is a driver action such as `{"action":"click","reference":"e3"}`; the page is read after the last.

use std::time::Duration;
use t3rnel_power_testing_agent::runtime::synthesize_dom_artefact;
use t3rnel_power_testing_checks::{catalogue, run_check, CheckContext};
use t3rnel_power_testing_drivers::{CdpDriver, DriverAction, SessionSpec, SurfaceDriver};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let url = args.next().ok_or_else(|| anyhow::anyhow!("give the address of a page"))?;
    let mut actions = Vec::new();
    while let Some(flag) = args.next() {
        anyhow::ensure!(flag == "--do", "unknown argument {flag}");
        let text = args.next().ok_or_else(|| anyhow::anyhow!("--do needs an action"))?;
        actions.push(serde_json::from_str::<DriverAction>(&text)?);
    }

    let mut spec = SessionSpec::default();
    spec.env.insert("CDP_PORT".into(), std::env::var("CDP_PORT")?);
    let mut driver = CdpDriver::new();
    driver.open(spec).await?;
    driver.act(DriverAction::Navigate { url }).await?;
    tokio::time::sleep(Duration::from_secs(8)).await;
    driver.snapshot().await?; // gives each control the reference an action names
    for action in actions {
        let said = serde_json::to_string(&action)?;
        match driver.act(action).await {
            Ok(done) => println!("did {said}: ok={} {:?} {}", done.ok, done.error, done.notes.join("; ")),
            Err(refused) => println!("refused {said}: {refused}"),
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }

    let snapshot = driver.snapshot().await?;
    println!("page {} | {}", snapshot.url, snapshot.title);
    for e in &snapshot.elements {
        let value = e.value.as_deref().map(|v| format!(" value={v:?}")).unwrap_or_default();
        println!("  {} {} {:?}{value}", e.reference, e.kind, e.name);
    }
    println!("head {}", serde_json::to_string(&snapshot.head)?);
    let mut context = CheckContext::new();
    context.artefacts.insert("dom_compressed".into(), synthesize_dom_artefact(&snapshot));
    for check in catalogue() {
        if check.needs_artefact.as_deref() == Some("dom_compressed") {
            let result = run_check(&check, &context);
            println!("check {:?} {:?} {}", check.id, result.verdict, result.detail);
        }
    }
    driver.close().await?;
    Ok(())
}
