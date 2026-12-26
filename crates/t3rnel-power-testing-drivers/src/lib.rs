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

/// Whether a helper can be started, and what to do when it cannot. npx is asked and not only looked for:
/// it is on every computer with Node.js, and the drivers never let it download a package.
async fn helper(bin: &str, pkg: &str) -> (bool, String) {
    if which::which(bin).is_ok() {
        return (true, format!("{bin} found on PATH"));
    }
    let asked = tokio::process::Command::new("npx")
        .args(["--no-install", &format!("--package={pkg}"), "-c", "true"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .status();
    match tokio::time::timeout(std::time::Duration::from_secs(10), asked).await {
        Ok(Ok(status)) if status.success() => (true, format!("{pkg} installed")),
        _ => (false, format!("not installed: run npm install --global {pkg}")),
    }
}

/// Inspects local host tooling for browser and mobile drivers.
pub async fn probe_environment() -> Vec<DriverDiagnostic> {
    let adb_ok = which::which("adb").is_ok();
    let artemis_ok = which::which("artemis-mcp").is_ok();
    let ((bridge_ok, bridge_detail), (pw_ok, pw_detail)) = tokio::join!(
        helper("mcp-session-bridge", SESSION_BRIDGE_PKG),
        helper("mcp-server-playwright", PLAYWRIGHT_MCP_PKG),
    );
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
            available: bridge_ok,
            detail: bridge_detail,
        },
        DriverDiagnostic {
            name: "playwright-mcp",
            available: pw_ok,
            detail: pw_detail,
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
            detail: if artemis_ok {
                "artemis-mcp binary on PATH".into()
            } else {
                "artemis-mcp binary not found on PATH".into()
            },
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helper_packages_name_one_exact_version() {
        for pkg in [SESSION_BRIDGE_PKG, PLAYWRIGHT_MCP_PKG] {
            let version = pkg.rsplit('@').next().unwrap();
            let parts: Vec<_> = version.split('.').collect();
            assert!(parts.len() == 3 && parts.iter().all(|p| p.parse::<u32>().is_ok()), "{pkg}");
        }
    }

    #[tokio::test]
    async fn a_helper_that_is_not_installed_is_not_called_ready() {
        let (ready, detail) = helper("t3pt-no-such-helper", "@t3ratech/no-such-helper@0.0.1").await;
        assert!(!ready);
        assert_eq!(detail, "not installed: run npm install --global @t3ratech/no-such-helper@0.0.1");
    }

    #[tokio::test]
    async fn a_helper_on_the_path_is_ready() {
        assert!(helper("sh", "@t3ratech/no-such-helper@0.0.1").await.0);
    }
}
