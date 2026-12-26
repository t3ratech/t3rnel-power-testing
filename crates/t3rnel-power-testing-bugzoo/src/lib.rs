//! Run reports plus the seeded-defect Bug Zoo SUT and calibration evaluator.

pub mod eval;
pub mod export;
pub mod score;
pub mod sut;
mod templates;
pub mod trackers;

pub use eval::*;
pub use export::*;
pub use score::*;
pub use sut::*;
pub use trackers::*;

use anyhow::Result;
use askama::Template;
use serde::Serialize;
use t3rnel_power_testing_core::*;
use t3rnel_power_testing_store::{self as store, Store};

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub run_id: RunId,
    pub project_id: ProjectId,
    pub run_name: String,
    pub run_state: String,
    pub cycles: u32,
    pub generated_at: chrono::DateTime<chrono::Utc>,
    pub verdict: String,
    pub summary: ReportSummary,
    pub findings: Vec<ReportFinding>,
    pub claims: ClaimRollup,
    pub gate: Option<GateSummary>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReportSummary {
    pub total_findings: usize,
    pub by_severity: std::collections::BTreeMap<String, usize>,
    pub by_status: std::collections::BTreeMap<String, usize>,
    pub confirmed: usize,
    pub reproduced: usize,
    pub flaky: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReportFinding {
    pub id: FindingId,
    pub title: String,
    pub description: String,
    pub severity: String,
    pub status: String,
    pub source: String,
    pub module: Option<String>,
    pub repro: Vec<String>,
    pub owner_hint: Option<String>,
    pub claim_ids: Vec<ClaimId>,
    pub judge_reproduced: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct ClaimRollup {
    pub total: usize,
    pub verified: usize,
    pub violated: usize,
    pub untestable: usize,
    pub not_yet_tested: usize,
    pub coverage: f32,
}

/// Claim coverage as the design defines it: untested and untestable (blocked) claims
/// stay in the denominator and score zero. Leaving them out reported 1 verified claim
/// out of 100 as 100% coverage.
pub fn claim_coverage(r: &ClaimRollup) -> f32 {
    if r.total == 0 {
        0.0
    } else {
        r.verified as f32 / r.total as f32
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct GateSummary {
    pub passed: bool,
    pub reasons: Vec<String>,
    pub evaluated_at: chrono::DateTime<chrono::Utc>,
}

pub async fn build(store: &Store, run_id: RunId) -> Result<Report> {
    let run = store::runs::get(store, run_id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("run {} not found", run_id))?;
    let findings = store::findings::for_run(store, run_id).await?;
    let claims = store::claims::for_project(store, run.project_id, None).await?;
    let gate = latest_gate(store, run_id).await?;

    let mut by_severity: std::collections::BTreeMap<String, usize> = Default::default();
    let mut by_status: std::collections::BTreeMap<String, usize> = Default::default();
    let mut confirmed = 0;
    let mut reproduced = 0;
    let mut flaky = 0;

    let rf: Vec<ReportFinding> = findings
        .iter()
        .map(|f| {
            *by_severity.entry(f.severity.as_str().to_string()).or_default() += 1;
            let status_str = serde_json::to_value(f.status)
                .ok()
                .and_then(|v| v.as_str().map(String::from))
                .unwrap_or_default();
            *by_status.entry(status_str.clone()).or_default() += 1;
            match f.status {
                FindingStatus::Confirmed => confirmed += 1,
                FindingStatus::Reproduced => reproduced += 1,
                FindingStatus::Flaky => flaky += 1,
                _ => {}
            }
            ReportFinding {
                id: f.id,
                title: f.title.clone(),
                description: f.description.clone(),
                severity: f.severity.as_str().to_string(),
                status: status_str,
                source: f.source.clone(),
                module: f.module.clone(),
                repro: f.repro.clone(),
                owner_hint: f.owner_hint.clone(),
                claim_ids: f.claim_ids.clone(),
                judge_reproduced: f.judge.as_ref().map(|j| j.reproduced),
            }
        })
        .collect();

    let mut rollup = ClaimRollup::default();
    for c in &claims {
        rollup.total += 1;
        match c.verdict {
            ClaimVerdict::Verified => rollup.verified += 1,
            ClaimVerdict::Violated => rollup.violated += 1,
            ClaimVerdict::Untestable => rollup.untestable += 1,
            ClaimVerdict::NotYetTested => rollup.not_yet_tested += 1,
        }
    }
    rollup.coverage = claim_coverage(&rollup);

    let verdict = if let Some(g) = &gate {
        if g.passed { "PASS".into() } else { "FAIL".into() }
    } else {
        "INCOMPLETE".into()
    };

    Ok(Report {
        run_id,
        project_id: run.project_id,
        run_name: run.name,
        run_state: run.state,
        cycles: run.cycle.max(0) as u32,
        generated_at: chrono::Utc::now(),
        verdict,
        summary: ReportSummary {
            total_findings: findings.len(),
            by_severity,
            by_status,
            confirmed,
            reproduced,
            flaky,
        },
        findings: rf,
        claims: rollup,
        gate,
    })
}

async fn latest_gate(store: &Store, run_id: RunId) -> Result<Option<GateSummary>> {
    let row = store::gates::latest_for_run(store, run_id).await?;
    Ok(row.map(|g| GateSummary {
        passed: g.passed,
        reasons: serde_json::from_value(g.reasons).unwrap_or_default(),
        evaluated_at: g.created_at,
    }))
}

pub fn render_html(report: &Report) -> Result<String> {
    Ok(templates::HtmlReport::from(report).render()?)
}

pub fn render_markdown(report: &Report) -> Result<String> {
    Ok(templates::MdReport::from(report).render()?)
}

pub fn render_json(report: &Report) -> Result<String> {
    Ok(serde_json::to_string_pretty(report)?)
}

#[cfg(test)]
mod coverage_tests {
    use super::*;

    #[test]
    fn untested_and_blocked_claims_count_against_coverage() {
        let r = ClaimRollup { total: 100, verified: 1, not_yet_tested: 99, ..Default::default() };
        assert!((claim_coverage(&r) - 0.01).abs() < 1e-6);
        let r = ClaimRollup { total: 4, verified: 2, untestable: 1, violated: 1, ..Default::default() };
        assert!((claim_coverage(&r) - 0.5).abs() < 1e-6);
        assert_eq!(claim_coverage(&ClaimRollup::default()), 0.0);
    }
}
