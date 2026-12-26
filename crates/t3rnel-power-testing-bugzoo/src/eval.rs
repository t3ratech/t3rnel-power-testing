//! Live Bug Zoo evaluator: discovers routes across consumer web, admin portal, and API
//! surfaces, executes all applicable deterministic checks, and measures recall/precision.

use anyhow::Context;
use crate::sut::{bugzoo_answer_key, spawn_bugzoo, BugZooMode};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use t3rnel_power_testing_checks::{catalogue, run_check, CheckContext};
use t3rnel_power_testing_core::{
    BuildIdentity, CheckKind, ClaimVerdict, Observation, ObservationId, ObservationSummary,
    RunId, SurfaceId, SurfaceKind,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BugZooEvalReport {
    pub mode: BugZooMode,
    pub total_seeded: usize,
    pub detected_check_ids: Vec<String>,
    pub missed_check_ids: Vec<String>,
    pub false_positive_check_ids: Vec<String>,
    pub recall: f32,
    pub precision: f32,
    pub false_positive_rate: f32,
    pub checks_executed: usize,
    pub elapsed_ms: u64,
}

/// Spawns a live BugZoo server on localhost, observes HTML/API surfaces via real HTTP calls,
/// evaluates ALL `CheckKind::Deterministic` checks in the catalogue over each captured state,
/// and scores recall, precision, and false-positive rate against `bugzoo_answer_key()`.
pub async fn evaluate_bugzoo(mode: BugZooMode) -> anyhow::Result<BugZooEvalReport> {
    let start = std::time::Instant::now();
    let (addr, handle) = spawn_bugzoo(mode).await?;
    let base = format!("http://{}", addr);
    let client = reqwest::Client::new();

    let mut contexts: Vec<CheckContext> = Vec::new();

    // 1. Web Consumer surface (default locale + RTL probe)
    let home_resp = client.get(format!("{base}/")).send().await?;
    let home_hdrs = format_headers(home_resp.headers());
    let home_html = home_resp.text().await?;
    let mut ctx_home = make_html_context(&base, None, &home_html, SurfaceKind::WebConsumer);
    ctx_home.artefacts.insert("response_headers".into(), home_hdrs);
    contexts.push(ctx_home);

    let ar_resp = client.get(format!("{base}/?locale=ar")).send().await?;
    let ar_hdrs = format_headers(ar_resp.headers());
    let ar_html = ar_resp.text().await?;
    let mut ctx_ar = make_html_context(
        &format!("{base}/?locale=ar"),
        Some("ar"),
        &ar_html,
        SurfaceKind::WebConsumer,
    );
    ctx_ar.artefacts.insert("response_headers".into(), ar_hdrs);
    contexts.push(ctx_ar);

    // 2. Web Admin surface discovered from navigation links (/admin)
    if home_html.contains("/admin") {
        let admin_resp = client.get(format!("{base}/admin")).send().await?;
        let admin_hdrs = format_headers(admin_resp.headers());
        let admin_html = admin_resp.text().await?;
        let mut ctx_admin_web =
            make_html_context(&format!("{base}/admin"), None, &admin_html, SurfaceKind::WebAdmin);
        ctx_admin_web
            .artefacts
            .insert("response_headers".into(), admin_hdrs);
        contexts.push(ctx_admin_web);
    }

    // 3. REST API & auth callback surfaces
    let admin_api = client.get(format!("{base}/api/admin/metrics")).send().await?;
    let admin_status = admin_api.status().as_u16();
    let admin_hdrs = format_headers(admin_api.headers());
    let mut ctx_admin_api = make_api_context(
        &format!("{base}/api/admin/metrics"),
        serde_json::json!({ "anon_protected_status": admin_status }).to_string(),
        admin_hdrs,
    );
    ctx_admin_api.surface_kind = Some(SurfaceKind::ApiRest);
    contexts.push(ctx_admin_api);

    let boom_resp = client.get(format!("{base}/api/boom")).send().await?;
    let boom_hdrs = format_headers(boom_resp.headers());
    let boom_body = boom_resp.text().await?;
    let mut ctx_boom = make_api_context(&format!("{base}/api/boom"), boom_body, boom_hdrs);
    ctx_boom.surface_kind = Some(SurfaceKind::ApiRest);
    contexts.push(ctx_boom);

    let cb_json: serde_json::Value = client
        .get(format!("{base}/auth/callback"))
        .send()
        .await?
        .json()
        .await?;
    let callback_url = cb_json
        .get("redirect_url")
        .and_then(|v| v.as_str())
        .map(|path| format!("{base}{path}"))
        .context("the callback names no address")?;
    let mut ctx_cb = make_api_context(
        &callback_url,
        cb_json.to_string(),
        String::new(),
    );
    ctx_cb.surface_kind = Some(SurfaceKind::WebConsumer);
    contexts.push(ctx_cb);

    handle.abort();

    // Run every deterministic check across all captured surface contexts without filtering by name.
    let det_defs: Vec<_> = catalogue()
        .into_iter()
        .filter(|d| d.kind == CheckKind::Deterministic)
        .collect();

    let mut failed_checks = BTreeSet::new();
    let mut checks_executed = 0usize;

    for ctx in &contexts {
        for def in &det_defs {
            let res = run_check(def, ctx);
            if res.verdict != ClaimVerdict::Untestable {
                checks_executed += 1;
            }
            if res.verdict == ClaimVerdict::Violated {
                failed_checks.insert(def.id.0.clone());
            }
        }
    }

    let expected_keys: BTreeSet<String> = match mode {
        BugZooMode::Defective => bugzoo_answer_key()
            .into_iter()
            .map(|d| d.check_id.to_string())
            .collect(),
        BugZooMode::Clean => BTreeSet::new(),
    };

    let detected_check_ids: Vec<String> = failed_checks
        .intersection(&expected_keys)
        .cloned()
        .collect();
    let missed_check_ids: Vec<String> = expected_keys
        .difference(&failed_checks)
        .cloned()
        .collect();
    let false_positive_check_ids: Vec<String> = failed_checks
        .difference(&expected_keys)
        .cloned()
        .collect();

    let total_seeded = expected_keys.len();
    let tp = detected_check_ids.len() as f32;
    let fp = false_positive_check_ids.len() as f32;
    let recall = if total_seeded > 0 {
        tp / total_seeded as f32
    } else {
        1.0
    };
    let precision = if (tp + fp) > 0.0 {
        tp / (tp + fp)
    } else {
        1.0
    };
    let false_positive_rate = if checks_executed > 0 {
        fp / checks_executed as f32
    } else {
        0.0
    };

    Ok(BugZooEvalReport {
        mode,
        total_seeded,
        detected_check_ids,
        missed_check_ids,
        false_positive_check_ids,
        recall,
        precision,
        false_positive_rate,
        checks_executed,
        elapsed_ms: start.elapsed().as_millis() as u64,
    })
}

fn format_headers(headers: &reqwest::header::HeaderMap) -> String {
    headers
        .iter()
        .filter_map(|(k, v)| v.to_str().ok().map(|vs| format!("{}: {}", k.as_str(), vs)))
        .collect::<Vec<_>>()
        .join("\n")
}

fn extract_html_title(html: &str) -> Option<String> {
    let low = html.to_ascii_lowercase();
    let start = low.find("<title>")? + 7;
    let end = low[start..].find("</title>")?;
    let title = html[start..start + end].trim();
    if title.is_empty() {
        None
    } else {
        Some(title.to_string())
    }
}

fn make_html_context(
    url: &str,
    locale: Option<&str>,
    html: &str,
    surface_kind: SurfaceKind,
) -> CheckContext {
    let mut ctx = CheckContext::new().with_surface_kind(surface_kind);
    let headings = if html.contains("<h1") {
        vec!["Heading".into()]
    } else {
        vec![]
    };
    ctx.observation = Some(Observation {
        id: ObservationId::new(),
        run_id: RunId::new(),
        surface_id: SurfaceId::new(),
        url: url.to_string(),
        state_fingerprint: format!("bz:{}", url),
        persona: None,
        theme: None,
        locale: locale.map(String::from),
        viewport: Some("1280x800".into()),
        build: BuildIdentity::default(),
        artefacts: Vec::new(),
        summary: ObservationSummary {
            title: extract_html_title(html),
            headings,
            landmark_roles: vec!["main".into()],
            interactive_count: 3,
            console_errors: 0,
            failed_requests: 0,
            notes: vec![],
        },
        captured_at: Utc::now(),
    });
    ctx.artefacts.insert("dom_compressed".into(), html.to_string());
    ctx
}

fn make_api_context(url: &str, api_body: String, headers: String) -> CheckContext {
    let mut ctx = CheckContext::new();
    ctx.observation = Some(Observation {
        id: ObservationId::new(),
        run_id: RunId::new(),
        surface_id: SurfaceId::new(),
        url: url.to_string(),
        state_fingerprint: format!("bz-api:{}", url),
        persona: None,
        theme: None,
        locale: None,
        viewport: None,
        build: BuildIdentity::default(),
        artefacts: Vec::new(),
        summary: ObservationSummary {
            title: Some("API Endpoint".into()),
            headings: vec![],
            landmark_roles: vec![],
            interactive_count: 0,
            console_errors: 0,
            failed_requests: 0,
            notes: vec![],
        },
        captured_at: Utc::now(),
    });
    if !api_body.is_empty() {
        ctx.artefacts.insert("api_response".into(), api_body);
    }
    if !headers.is_empty() {
        ctx.artefacts.insert("response_headers".into(), headers);
    }
    ctx
}

/// Executes the three-surface Flutter-web marketplace workflow (`consumer`, `provider`, `admin`)
/// and compares UI-reported completion against persisted backend DB state.
pub async fn verify_three_surface_marketplace_workflow(mode: BugZooMode) -> anyhow::Result<(bool, String)> {
    let (addr, handle) = spawn_bugzoo(mode).await?;
    let base = format!("http://{}", addr);
    let client = reqwest::Client::new();

    for path in ["/flutter/consumer", "/flutter/provider", "/flutter/admin"] {
        let html = client.get(format!("{base}{path}")).send().await?.text().await?;
        if !html.contains("<flt-glass-pane>") || !html.contains("<flt-semantics-host>") {
            handle.abort();
            return Ok((false, format!("surface {path} missing Flutter semantics tree")));
        }
    }

    client
        .post(format!("{base}/api/marketplace/requests"))
        .json(&serde_json::json!({
            "id": "req-1",
            "customer": "alice",
            "title": "Calibrate inverter"
        }))
        .send()
        .await?
        .error_for_status()?;

    client
        .post(format!("{base}/api/marketplace/requests/req-1/bid"))
        .json(&serde_json::json!({ "provider": "bob", "amount_cents": 25000 }))
        .send()
        .await?
        .error_for_status()?;

    client
        .post(format!("{base}/api/marketplace/requests/req-1/accept"))
        .send()
        .await?
        .error_for_status()?;

    let ui_done: serde_json::Value = client
        .post(format!("{base}/api/marketplace/requests/req-1/complete"))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let ui_status = ui_done.get("status").and_then(|v| v.as_str()).unwrap_or("");

    let db_state: serde_json::Value = client
        .get(format!("{base}/api/marketplace/db-state"))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let persisted_status = db_state
        .pointer("/requests/0/status")
        .and_then(|v| v.as_str())
        .unwrap_or("");

    handle.abort();

    if ui_status != persisted_status {
        return Ok((
            false,
            format!(
                "UI/DB truth divergence detected: UI reported '{ui_status}' while DB persisted '{persisted_status}'"
            ),
        ));
    }
    Ok((true, "clean three-surface Flutter-web and DB truth agreement".into()))
}

#[cfg(test)]
mod eval_tests {
    use super::*;

    #[tokio::test]
    async fn clean_bugzoo_has_zero_false_positives() {
        let rep = evaluate_bugzoo(BugZooMode::Clean).await.unwrap();
        assert!(
            rep.false_positive_check_ids.is_empty(),
            "unexpected FPs: {:?}",
            rep.false_positive_check_ids
        );
        assert_eq!(rep.precision, 1.0);
        assert!(rep.checks_executed > 20);
    }

    #[tokio::test]
    async fn defective_bugzoo_catches_seeded_defects_with_high_recall() {
        let rep = evaluate_bugzoo(BugZooMode::Defective).await.unwrap();
        assert!(
            rep.missed_check_ids.is_empty(),
            "missed seeded checks: {:?}",
            rep.missed_check_ids
        );
        assert_eq!(rep.recall, 1.0);
        assert_eq!(rep.precision, 1.0);
    }

    #[tokio::test]
    async fn three_surface_flutter_web_workflow_distinguishes_clean_and_defective_db_truth() {
        let (clean_ok, _) = verify_three_surface_marketplace_workflow(BugZooMode::Clean)
            .await
            .unwrap();
        assert!(clean_ok);

        let (def_ok, detail) = verify_three_surface_marketplace_workflow(BugZooMode::Defective)
            .await
            .unwrap();
        assert!(!def_ok);
        assert!(detail.contains("UI/DB truth divergence"));
    }
}
