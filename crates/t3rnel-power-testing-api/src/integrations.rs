//! Tracker integrations, finding export, and Connectors catalog routes.

use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::IntoResponse,
    Json,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use t3rnel_power_testing_bugzoo::{T3cTracker, TrackerConnector};
use t3rnel_power_testing_core::FindingId;
use t3rnel_power_testing_store as store;
use uuid::Uuid;

use crate::state::{ApiError, ApiState};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IntegrationEntry {
    pub name: String,
    pub kind: String,
    pub platform: String,
}

#[derive(Debug, Deserialize)]
pub struct AddIntegrationReq {
    pub name: String,
    #[serde(default = "default_kind")]
    pub kind: String,
    #[serde(default = "default_platform")]
    pub platform: String,
}

/// Where T3rnel Connectors is bought and downloaded. A Power Testing plan includes it.
pub const CONNECTORS_URL: &str = "https://marketplace.t3ratech.co.zw/package?slug=t3rnel-connectors";

fn default_kind() -> String {
    "t3c".to_string()
}

fn default_platform() -> String {
    "zoho-projects".to_string()
}

#[derive(Debug, Deserialize)]
pub struct ExportFindingReq {
    #[serde(default = "default_platform")]
    pub tracker: String,
}

pub async fn list_integrations(State(st): State<ApiState>) -> Result<impl IntoResponse, ApiError> {
    let raw = store::settings::get_state(&st.store, "integrations.list")
        .await
        .ok()
        .flatten();
    let entries: Vec<IntegrationEntry> = raw
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let t3c_installed = T3cTracker::new("zoho-projects").is_installed();
    Ok(Json(json!({
        "integrations": entries,
        "t3c_installed": t3c_installed,
    })))
}

pub async fn add_integration(
    State(st): State<ApiState>,
    Json(req): Json<AddIntegrationReq>,
) -> Result<impl IntoResponse, ApiError> {
    let raw = store::settings::get_state(&st.store, "integrations.list")
        .await
        .ok()
        .flatten();
    let mut entries: Vec<IntegrationEntry> = raw
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();

    let entry = IntegrationEntry {
        name: req.name,
        kind: req.kind,
        platform: req.platform,
    };
    entries.retain(|e| e.name != entry.name);
    entries.push(entry.clone());

    let serialized = serde_json::to_string(&entries)
        .map_err(|e| ApiError(anyhow::anyhow!("{e}"), StatusCode::INTERNAL_SERVER_ERROR))?;
    store::settings::set_state(&st.store, "integrations.list", &serialized).await?;

    Ok((StatusCode::CREATED, Json(json!({ "integration": entry }))))
}

pub async fn export_finding(
    State(st): State<ApiState>,
    Path(id): Path<String>,
    body: Option<Json<ExportFindingReq>>,
) -> Result<impl IntoResponse, ApiError> {
    let uuid = Uuid::parse_str(&id)
        .map_err(|_| ApiError::bad(format!("invalid finding id: {id}")))?;
    let fid = FindingId(uuid);
    let finding = store::findings::get(&st.store, fid)
        .await?
        .ok_or_else(|| ApiError::not_found(&format!("finding {id}")))?;

    let tracker_name = body
        .map(|b| b.0.tracker)
        .unwrap_or_else(|| "zoho-projects".to_string());
    let connector = T3cTracker::new(&tracker_name);
    if !connector.is_installed() {
        return Ok((
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "error": "t3c is not installed",
                "action": "Get it in Settings -> Connectors or run `t3pt connectors get t3c`",
                "installed": false,
            })),
        ));
    }

    let link = connector
        .create(&crate::auto_export::tracker_finding(&finding))
        .await
        .map_err(|e| ApiError(e, StatusCode::INTERNAL_SERVER_ERROR))?;

    Ok((StatusCode::OK, Json(json!({ "link": link }))))
}

pub async fn list_connectors() -> impl IntoResponse {
    let t3c_installed = T3cTracker::new("zoho-projects").is_installed();
    let t3rnel_browser_installed = which::which("t3rnel-browser").is_ok()
        || which::which("mcp-session-bridge").is_ok();
    Json(json!({
        "connectors": [
            {
                "id": "t3rnel-browser",
                "name": "T3rnel Browser",
                "category": "browser",
                "recommended": true,
                "installed": t3rnel_browser_installed,
                "summary": "Recommended driver with signed-in session bridge, live DOM, network, console and screenshot inspection.",
                "tradeoffs": "Supports Chromium-based browsers; does not support Firefox or WebKit."
            },
            {
                "id": "playwright-mcp",
                "name": "Playwright MCP",
                "category": "browser",
                "recommended": false,
                "installed": which::which("playwright-mcp").is_ok(),
                "summary": "Cross-engine browser automation via Playwright MCP.",
                "tradeoffs": "Supports Firefox and WebKit (which T3rnel Browser does not); lacks T3rnel signed-in session bridge."
            },
            {
                "id": "t3c",
                "name": "T3rnel Connectors (t3c)",
                "category": "tracker",
                "recommended": true,
                "installed": t3c_installed,
                "summary": "Idempotent issue, CRM and bookkeeping export across Zoho Projects/Books/CRM and bring-your-own MCP.",
                "get_it": CONNECTORS_URL
            },
            {
                "id": "slack",
                "name": "Slack notices",
                "category": "notices",
                "recommended": false,
                "installed": t3c_installed,
                "requires": "t3c",
                "plan": "Basic",
                "summary": "Every finding and every step that follows, posted in a Slack channel within a minute.",
                "connect": "t3c connect slack",
                "get_it": CONNECTORS_URL
            },
            {
                "id": "whatsapp",
                "name": "WhatsApp notices",
                "category": "notices",
                "recommended": false,
                "installed": t3c_installed,
                "requires": "t3c",
                "plan": "Basic",
                "summary": "One message to your phone for each new finding, through your WhatsApp Business account.",
                "connect": "t3c connect whatsapp",
                "get_it": CONNECTORS_URL
            },
            {
                "id": "t3rnel-os",
                "name": "T3rnel OS",
                "category": "notices",
                "recommended": false,
                "installed": which::which("t3rnel").is_ok(),
                "requires": "t3c",
                "summary": "Hands every finding to T3rnel OS, which sends it to the Slack channels and phones set up there.",
                "connect": "t3c connect t3rnel"
            }
        ]
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn slack_and_whatsapp_are_offered_as_extras_with_a_way_to_get_and_connect_them() {
        let body = axum::body::to_bytes(list_connectors().await.into_response().into_body(), 100_000).await.unwrap();
        let all: serde_json::Value = serde_json::from_slice(&body).unwrap();
        for id in ["slack", "whatsapp"] {
            let c = all["connectors"].as_array().unwrap().iter().find(|c| c["id"] == id).unwrap();
            assert_eq!((c["requires"].as_str(), c["get_it"].as_str()), (Some("t3c"), Some(CONNECTORS_URL)));
            assert_eq!(c["connect"], format!("t3c connect {id}"));
        }
        assert!(!String::from_utf8_lossy(&body).contains("t3ratech.com"), "that host does not exist");
    }
}
