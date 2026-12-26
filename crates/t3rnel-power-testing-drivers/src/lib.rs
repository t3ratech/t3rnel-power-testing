//! Surface drivers for browser, mobile, and HTTP protocol execution.

pub mod adb;
pub mod artemis;
pub mod cdp;
pub mod flutter_web;
pub mod http;
pub mod mcp;
pub mod playwright_mcp;
pub mod scanners;
pub mod session_bridge;
pub mod traits;

pub use adb::*;
pub use artemis::*;
pub use cdp::*;
pub use flutter_web::*;
pub use http::*;
pub use mcp::*;
pub use playwright_mcp::*;
pub use scanners::*;
pub use session_bridge::*;
pub use traits::*;

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct DriverDiagnostic {
    pub name: &'static str,
    pub available: bool,
    pub detail: String,
}

/// Inspects local host tooling for browser and mobile drivers.
pub async fn probe_environment() -> Vec<DriverDiagnostic> {
    let node_ok = which::which("npx").is_ok() || which::which("node").is_ok();
    let adb_ok = which::which("adb").is_ok();
    let artemis_ok = which::which("artemis-mcp").is_ok() || (node_ok && adb_ok);
    let pw_ok = which::which("mcp-server-playwright").is_ok() || node_ok;
    let cdp_port = std::env::var("T3PT_CDP_PORT").unwrap_or_else(|_| "9222".into());

    let cdp_ok = reqwest::Client::new()
        .get(format!("http://127.0.0.1:{}/json/version", cdp_port))
        .timeout(std::time::Duration::from_millis(600))
        .send()
        .await
        .map(|r| r.status().is_success())
        .unwrap_or(false);

    vec![
        DriverDiagnostic {
            name: "t3rnel-session-bridge",
            available: which::which("mcp-session-bridge").is_ok() || node_ok,
            detail: bridge_hint(),
        },
        DriverDiagnostic {
            name: "playwright-mcp",
            available: pw_ok,
            detail: if which::which("mcp-server-playwright").is_ok() {
                "mcp-server-playwright binary on PATH".into()
            } else if node_ok {
                format!("pinned {} via npx --no-install", PLAYWRIGHT_MCP_PKG)
            } else {
                "requires mcp-server-playwright or Node.js 20+".into()
            },
        },
        DriverDiagnostic {
            name: "flutter-web",
            available: pw_ok || cdp_ok,
            detail: if pw_ok {
                "Playwright MCP semantics bridge available".into()
            } else if cdp_ok {
                format!("CDP fallback semantics bridge on 127.0.0.1:{}", cdp_port)
            } else {
                "requires playwright-mcp or CDP on 127.0.0.1".into()
            },
        },
        DriverDiagnostic {
            name: "cdp",
            available: cdp_ok,
            detail: if cdp_ok {
                format!("DevTools endpoint active on 127.0.0.1:{}", cdp_port)
            } else {
                format!("no Chrome DevTools endpoint on 127.0.0.1:{}", cdp_port)
            },
        },
        DriverDiagnostic {
            name: "adb",
            available: adb_ok,
            detail: if adb_ok {
                "adb binary found on PATH".into()
            } else {
                "adb binary not found on PATH".into()
            },
        },
        DriverDiagnostic {
            name: "artemis-mcp",
            available: artemis_ok,
            detail: if which::which("artemis-mcp").is_ok() {
                "artemis-mcp binary on PATH".into()
            } else {
                format!("pinned {} via npx --no-install", ARTEMIS_MCP_PKG)
            },
        },
    ]
}
