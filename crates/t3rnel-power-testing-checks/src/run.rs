//! Check execution over an observation and its fetched artefacts.

use crate::registry::{run_check, CheckContext, Registry};
use anyhow::Result;
use serde_json::Value;
use t3rnel_power_testing_core::*;
use t3rnel_power_testing_store::Store;

/// Supplies artefact text by role for a given observation.
#[async_trait::async_trait]
pub trait ArtefactFetcher: Send + Sync {
    async fn fetch(&self, observation: &Observation, role: &str) -> Option<String>;
}

/// Outcome of running checks against one observation.
#[derive(Debug)]
pub struct CheckRun {
    pub results: Vec<CheckResult2>,
}

#[derive(Debug)]
pub struct CheckResult2 {
    pub check_id: CheckId,
    pub verdict: ClaimVerdict,
    pub detail: String,
    pub severity: Severity,
}

/// Run selected checks against an observation.
pub async fn run_for_observation(
    _store: &Store,
    registry: &Registry,
    fetcher: &dyn ArtefactFetcher,
    observation: &Observation,
    check_ids: &[CheckId],
) -> Result<Vec<CheckResult2>> {
    let defs = registry.resolve(check_ids);
    let mut ctx = CheckContext::new();
    ctx.observation = Some(observation.clone());

    for def in &defs {
        if let Some(role) = &def.needs_artefact {
            if !ctx.artefacts.contains_key(role) {
                if let Some(text) = fetcher.fetch(observation, role).await {
                    ctx.artefacts.insert(role.clone(), text);
                }
            }
        }
    }

    if defs
        .iter()
        .any(|d| d.id.family() == "A11Y" || d.id.family() == "SEC")
        && !ctx.artefacts.contains_key("dom_compressed")
    {
        if let Some(text) = fetcher.fetch(observation, "dom_compressed").await {
            ctx.artefacts.insert("dom_compressed".into(), text);
        }
    }

    let results = defs
        .iter()
        .map(|d| {
            let r = run_check(d, &ctx);
            CheckResult2 {
                check_id: r.check_id,
                verdict: r.verdict,
                detail: r.detail,
                severity: d.severity,
            }
        })
        .collect();
    Ok(results)
}

/// Convert check results into an event payload.
pub fn results_payload(results: &[CheckResult2]) -> Value {
    serde_json::json!({
        "results": results.iter().map(|r| serde_json::json!({
            "check_id": r.check_id.0,
            "verdict": r.verdict.as_str(),
            "severity": r.severity.as_str(),
            "detail": r.detail,
        })).collect::<Vec<_>>()
    })
}
