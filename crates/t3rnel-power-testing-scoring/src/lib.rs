//! Scoring, readiness gate evaluation, waivers, Rating Cube, and baseline regression diffing.

use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use t3rnel_power_testing_core::*;
use t3rnel_power_testing_store::{self as store, Store};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GateReport {
    pub run_id: RunId,
    pub cycle: u32,
    pub passed: bool,
    pub reasons: Vec<String>,
    pub metrics: GateMetrics,
    pub evaluated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GateMetrics {
    pub claims_total: u32,
    pub claims_verified: u32,
    pub claims_violated: u32,
    pub claims_untestable: u32,
    pub claims_not_tested: u32,
    pub verified_ratio: f32,
    pub findings_critical: u32,
    pub findings_high: u32,
    pub findings_medium: u32,
    pub findings_low: u32,
    pub flaky_count: u32,
    #[serde(default)]
    pub waived_count: u32,
    pub new_findings: u32,
    pub check_pass_rate: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RatingCell {
    pub surface: String,
    pub module: String,
    pub family: String,
    pub claims_total: u32,
    pub claims_verified: u32,
    pub findings_blocking: u32,
    pub findings_total: u32,
    pub checks_passed: u32,
    pub checks_failed: u32,
    #[serde(default)]
    pub checks_untestable: u32,
    pub coverage_pct: f32,
    pub pass_rate_pct: f32,
    pub grade: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RatingCube {
    pub project_id: ProjectId,
    pub run_id: Option<RunId>,
    pub overall_grade: String,
    pub overall_score: f32,
    #[serde(default)]
    pub insufficient_data: bool,
    pub cells: Vec<RatingCell>,
    pub baseline_diff: Option<BaselineDiff>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BaselineDiff {
    pub baseline_run_id: RunId,
    pub baseline_run_name: String,
    #[serde(default)]
    pub is_pinned: bool,
    pub delta_verified_ratio: f32,
    pub delta_critical: i32,
    pub delta_high: i32,
    pub delta_check_pass_rate: f32,
    pub new_blocking_titles: Vec<String>,
    pub resolved_titles: Vec<String>,
    pub regressed: bool,
}

pub async fn compute(store: &Store, run_id: RunId, project_id: ProjectId, cycle: u32) -> Result<GateMetrics> {
    let mut claims = store::claims::for_project(store, project_id, None).await?;
    claims.retain(|c| !c.stale);
    let mut m = GateMetrics::default();
    for c in &claims {
        m.claims_total += 1;
        match c.verdict {
            ClaimVerdict::Verified => m.claims_verified += 1,
            ClaimVerdict::Violated => m.claims_violated += 1,
            ClaimVerdict::Untestable => m.claims_untestable += 1,
            ClaimVerdict::NotYetTested => m.claims_not_tested += 1,
        }
    }
    m.verified_ratio = if m.claims_total > 0 {
        m.claims_verified as f32 / m.claims_total as f32
    } else {
        0.0
    };

    let findings = store::findings::for_run(store, run_id).await?;
    for f in &findings {
        if matches!(f.status, FindingStatus::Waived) {
            m.waived_count += 1;
            continue;
        }
        if matches!(
            f.status,
            FindingStatus::Rejected | FindingStatus::Duplicate | FindingStatus::Fixed
        ) {
            continue;
        }
        match f.severity {
            Severity::Critical => m.findings_critical += 1,
            Severity::High => m.findings_high += 1,
            Severity::Medium => m.findings_medium += 1,
            Severity::Low => m.findings_low += 1,
        }
        if matches!(f.status, FindingStatus::Flaky) {
            m.flaky_count += 1;
        }
    }

    let prev_runs = store::runs::list_for_project(store, project_id).await?;
    if let Some(prev) = prev_runs.iter().find(|r| r.id != run_id && r.state != "draft") {
        let prev_findings = store::findings::for_run(store, prev.id).await?;
        let prev_titles: HashSet<String> =
            prev_findings.iter().map(|f| f.title.to_lowercase()).collect();
        m.new_findings = findings
            .iter()
            .filter(|f| {
                !matches!(
                    f.status,
                    FindingStatus::Rejected
                        | FindingStatus::Duplicate
                        | FindingStatus::Waived
                        | FindingStatus::Fixed
                )
            })
            .filter(|f| !prev_titles.contains(&f.title.to_lowercase()))
            .filter(|f| f.severity.blocks_gate())
            .count() as u32;
    }

    let check_events = store::events::after(
        store,
        run_id,
        0,
        100_000,
        Some(&[EventKind::CheckResult]),
        None,
    )
    .await?;
    let (mut pass, mut total) = (0u32, 0u32);
    for ev in &check_events {
        if let Some(v) = ev.payload.get("verdict").and_then(|v| v.as_str()) {
            match v {
                "verified" | "pass" | "passed" => {
                    total += 1;
                    pass += 1;
                }
                "violated" | "fail" | "failed" => {
                    total += 1;
                }
                _ => {}
            }
        }
    }
    m.check_pass_rate = if total > 0 { pass as f32 / total as f32 } else { 1.0 };
    let _ = cycle;
    Ok(m)
}

#[derive(Debug, Clone)]
pub struct GateThresholds {
    pub max_critical: u32,
    pub max_high: u32,
    pub min_verified_ratio: f32,
    pub max_new_findings: u32,
}

impl Default for GateThresholds {
    fn default() -> Self {
        Self {
            max_critical: 0,
            max_high: 3,
            min_verified_ratio: 0.5,
            max_new_findings: 5,
        }
    }
}

pub async fn evaluate(
    store: &Store,
    run_id: RunId,
    project_id: ProjectId,
    cycle: u32,
    thresholds: &GateThresholds,
) -> Result<GateReport> {
    let metrics = compute(store, run_id, project_id, cycle).await?;
    let mut reasons = Vec::new();
    let mut passed = true;

    if metrics.findings_critical > thresholds.max_critical {
        reasons.push(format!(
            "{} critical findings (max {})",
            metrics.findings_critical, thresholds.max_critical
        ));
        passed = false;
    }
    if metrics.findings_high > thresholds.max_high {
        reasons.push(format!(
            "{} high findings (max {})",
            metrics.findings_high, thresholds.max_high
        ));
        passed = false;
    }
    if metrics.verified_ratio < thresholds.min_verified_ratio && metrics.claims_total > 0 {
        reasons.push(format!(
            "claim verified ratio {:.0}% < {:.0}%",
            metrics.verified_ratio * 100.0,
            thresholds.min_verified_ratio * 100.0
        ));
        passed = false;
    }
    if metrics.new_findings > thresholds.max_new_findings {
        reasons.push(format!(
            "{} new gate-blocking findings vs previous run",
            metrics.new_findings
        ));
        passed = false;
    }
    if metrics.check_pass_rate < 0.8 && metrics.claims_total > 0 {
        reasons.push(format!(
            "check pass rate {:.0}% < 80%",
            metrics.check_pass_rate * 100.0
        ));
        passed = false;
    }

    let report = GateReport {
        run_id,
        cycle,
        passed,
        reasons,
        metrics,
        evaluated_at: Utc::now(),
    };

    let reasons_val = serde_json::to_value(&report.reasons)?;
    let metrics_val = serde_json::to_value(&report.metrics)?;
    store::gates::insert(store, run_id, cycle, passed, &reasons_val, &metrics_val).await?;

    Ok(report)
}

/// Applies an explicit operator waiver to a finding, storing the justification
/// and removing it from blocking gate failure totals.
pub async fn apply_waiver(
    store: &Store,
    finding_id: FindingId,
    reason: &str,
    waived_by: &str,
) -> Result<Finding> {
    let mut f = store::findings::get(store, finding_id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("finding {} not found", finding_id))?;
    if reason.trim().len() < 4 {
        anyhow::bail!("waiver justification must be at least 4 characters");
    }
    f.status = FindingStatus::Waived;
    let existing_notes = f
        .judge
        .as_ref()
        .map(|j| format!("{} | ", j.notes))
        .unwrap_or_default();
    f.judge = Some(JudgeVerdict {
        reproduced: f.judge.as_ref().map(|j| j.reproduced).unwrap_or(false),
        confidence: f.judge.as_ref().map(|j| j.confidence).unwrap_or(1.0),
        replay_run_id: f.judge.as_ref().and_then(|j| j.replay_run_id),
        notes: format!("{}WAIVED by {}: {}", existing_notes, waived_by, reason.trim()),
        judged_at: Utc::now(),
    });
    f.updated_at = Utc::now();
    store::findings::upsert(store, &f).await?;
    Ok(f)
}

/// Computes the 3D Surface × Module × CheckFamily Rating Cube and baseline regression diff.
pub async fn compute_rating_cube(
    store: &Store,
    project_id: ProjectId,
    run_id: Option<RunId>,
) -> Result<RatingCube> {
    let surfaces = store::misc::surfaces_for_project(store, project_id).await?;
    let surface_names: BTreeMap<SurfaceId, String> =
        surfaces.into_iter().map(|s| (s.id, s.name)).collect();

    let effective_run_id = match run_id {
        Some(r) => Some(r),
        None => store::runs::list_for_project(store, project_id)
            .await?
            .into_iter()
            .find(|r| r.state != "draft")
            .map(|r| r.id),
    };

    let mut claims = store::claims::for_project(store, project_id, None).await?;
    claims.retain(|c| !c.stale);
    let findings = if let Some(rid) = effective_run_id {
        store::findings::for_run(store, rid).await?
    } else {
        store::findings::for_project(store, project_id, None).await?
    };
    let check_events = if let Some(rid) = effective_run_id {
        store::events::after(store, rid, 0, 100_000, Some(&[EventKind::CheckResult]), None).await?
    } else {
        Vec::new()
    };

    let mut cells_map: BTreeMap<(String, String, String), CellAcc> = BTreeMap::new();

    for c in &claims {
        let module = c.module.clone().unwrap_or_else(|| "core".into());
        let target_surfaces: Vec<String> = if c.surfaces.is_empty() {
            vec!["all-surfaces".into()]
        } else {
            c.surfaces
                .iter()
                .map(|sid| surface_names.get(sid).cloned().unwrap_or_else(|| sid.to_string()))
                .collect()
        };
        for surf in target_surfaces {
            let acc = cells_map
                .entry((surf, module.clone(), "CLAIMS".into()))
                .or_default();
            acc.claims_total += 1;
            if matches!(c.verdict, ClaimVerdict::Verified) {
                acc.claims_verified += 1;
            }
        }
    }

    for f in &findings {
        if matches!(
            f.status,
            FindingStatus::Rejected | FindingStatus::Duplicate | FindingStatus::Waived | FindingStatus::Fixed
        ) {
            continue;
        }
        let surf = f
            .surface
            .and_then(|sid| surface_names.get(&sid).cloned())
            .unwrap_or_else(|| "general".into());
        let module = f.module.clone().unwrap_or_else(|| "core".into());
        let family = f
            .source
            .split('-')
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or("GEN")
            .to_uppercase();
        let acc = cells_map.entry((surf, module, family)).or_default();
        acc.findings_total += 1;
        if f.severity.blocks_gate() {
            acc.findings_blocking += 1;
        }
    }

    for ev in &check_events {
        let check_id = ev
            .payload
            .get("check_id")
            .and_then(|v| v.as_str())
            .unwrap_or("CHK");
        let family = check_id.split('-').next().unwrap_or("CHK").to_uppercase();
        let surf = ev
            .actor
            .surface
            .as_deref()
            .or_else(|| ev.payload.get("surface_id").and_then(|v| v.as_str()))
            .map(|sid| {
                SurfaceId::parse(sid)
                    .ok()
                    .and_then(|id| surface_names.get(&id).cloned())
                    .unwrap_or_else(|| sid.to_string())
            })
            .unwrap_or_else(|| "general".into());
        let verdict = ev.payload.get("verdict").and_then(|v| v.as_str()).unwrap_or("");
        let acc = cells_map
            .entry((surf, "surface".into(), family))
            .or_default();
        match verdict {
            "verified" | "pass" | "passed" => acc.checks_passed += 1,
            "violated" | "fail" | "failed" => acc.checks_failed += 1,
            _ => acc.checks_untestable += 1,
        }
    }

    let (cells, overall_score, overall_grade, insufficient_data) = score_cells(cells_map);

    let baseline_diff = if let Some(rid) = effective_run_id {
        compute_baseline_diff(store, rid, project_id).await?
    } else {
        None
    };

    Ok(RatingCube {
        project_id,
        run_id: effective_run_id,
        overall_grade,
        overall_score,
        insufficient_data,
        cells,
        baseline_diff,
    })
}

#[derive(Default)]
struct CellAcc {
    claims_total: u32,
    claims_verified: u32,
    findings_blocking: u32,
    findings_total: u32,
    checks_passed: u32,
    checks_failed: u32,
    checks_untestable: u32,
}

fn score_cells(
    cells_map: BTreeMap<(String, String, String), CellAcc>,
) -> (Vec<RatingCell>, f32, String, bool) {
    let mut cells = Vec::with_capacity(cells_map.len());
    let mut score_sum = 0.0f32;
    let mut scored_count = 0usize;

    for ((surface, module, family), a) in cells_map {
        let chk_total = a.checks_passed + a.checks_failed;
        let has_evidence = a.claims_total > 0 || chk_total > 0 || a.findings_total > 0;
        if !has_evidence {
            cells.push(RatingCell {
                surface,
                module,
                family,
                claims_total: a.claims_total,
                claims_verified: a.claims_verified,
                findings_blocking: a.findings_blocking,
                findings_total: a.findings_total,
                checks_passed: a.checks_passed,
                checks_failed: a.checks_failed,
                checks_untestable: a.checks_untestable,
                coverage_pct: 0.0,
                pass_rate_pct: 0.0,
                grade: "N/A".into(),
            });
            continue;
        }

        let coverage_pct = if a.claims_total > 0 {
            (a.claims_verified as f32 / a.claims_total as f32) * 100.0
        } else if chk_total > 0 {
            let total_seen = chk_total + a.checks_untestable;
            (chk_total as f32 / total_seen.max(1) as f32) * 100.0
        } else {
            0.0
        };
        let pass_rate_pct = if chk_total > 0 {
            (a.checks_passed as f32 / chk_total as f32) * 100.0
        } else if a.findings_total > 0 {
            (100.0 - (a.findings_total as f32 * 25.0)).max(0.0)
        } else {
            coverage_pct
        };
        let penalty = (a.findings_blocking as f32 * 30.0) + (a.findings_total as f32 * 5.0);
        let cell_score = ((coverage_pct * 0.4 + pass_rate_pct * 0.6) - penalty).clamp(0.0, 100.0);
        score_sum += cell_score;
        scored_count += 1;
        cells.push(RatingCell {
            surface,
            module,
            family,
            claims_total: a.claims_total,
            claims_verified: a.claims_verified,
            findings_blocking: a.findings_blocking,
            findings_total: a.findings_total,
            checks_passed: a.checks_passed,
            checks_failed: a.checks_failed,
            checks_untestable: a.checks_untestable,
            coverage_pct,
            pass_rate_pct,
            grade: letter_grade(cell_score),
        });
    }

    if scored_count == 0 {
        (cells, 0.0, "N/A".into(), true)
    } else {
        let overall_score = score_sum / scored_count as f32;
        let overall_grade = letter_grade(overall_score);
        (cells, overall_score, overall_grade, false)
    }
}

pub async fn compute_baseline_diff(
    store: &Store,
    run_id: RunId,
    project_id: ProjectId,
) -> Result<Option<BaselineDiff>> {
    let mut is_pinned = false;
    let pinned_run = match store::projects::get(store, project_id).await? {
        Some(proj) => match proj.baseline_run_id {
            Some(bid) if bid != run_id => {
                is_pinned = true;
                store::runs::get(store, bid).await?
            }
            _ => None,
        },
        None => None,
    };

    let prev = match pinned_run {
        Some(r) => r,
        None => {
            is_pinned = false;
            let runs = store::runs::list_for_project(store, project_id).await?;
            let Some(fallback) = runs.into_iter().find(|r| r.id != run_id && r.state != "draft")
            else {
                return Ok(None);
            };
            fallback
        }
    };

    let cur_m = compute(store, run_id, project_id, 0).await?;
    let prev_m = compute(store, prev.id, project_id, 0).await?;

    let cur_findings = store::findings::for_run(store, run_id).await?;
    let prev_findings = store::findings::for_run(store, prev.id).await?;

    Ok(Some(calculate_baseline_diff(
        prev.id,
        prev.name,
        is_pinned,
        &cur_m,
        &prev_m,
        &cur_findings,
        &prev_findings,
    )))
}

pub fn calculate_baseline_diff(
    baseline_run_id: RunId,
    baseline_run_name: String,
    is_pinned: bool,
    cur_m: &GateMetrics,
    prev_m: &GateMetrics,
    cur_findings: &[Finding],
    prev_findings: &[Finding],
) -> BaselineDiff {
    let is_active_blocking = |f: &Finding| -> bool {
        f.severity.blocks_gate()
            && !matches!(
                f.status,
                FindingStatus::Rejected
                    | FindingStatus::Duplicate
                    | FindingStatus::Waived
                    | FindingStatus::Fixed
            )
    };

    let cur_titles: HashSet<String> = cur_findings
        .iter()
        .filter(|f| is_active_blocking(f))
        .map(|f| f.title.clone())
        .collect();
    let prev_titles: HashSet<String> = prev_findings
        .iter()
        .filter(|f| is_active_blocking(f))
        .map(|f| f.title.clone())
        .collect();

    let new_blocking_titles: Vec<String> = cur_titles.difference(&prev_titles).cloned().collect();
    let resolved_titles: Vec<String> = prev_titles.difference(&cur_titles).cloned().collect();

    let delta_critical = cur_m.findings_critical as i32 - prev_m.findings_critical as i32;
    let delta_high = cur_m.findings_high as i32 - prev_m.findings_high as i32;
    let delta_verified_ratio = cur_m.verified_ratio - prev_m.verified_ratio;
    let delta_check_pass_rate = cur_m.check_pass_rate - prev_m.check_pass_rate;
    let regressed = delta_critical > 0
        || delta_high > 0
        || !new_blocking_titles.is_empty()
        || delta_check_pass_rate < -0.05;

    BaselineDiff {
        baseline_run_id,
        baseline_run_name,
        is_pinned,
        delta_verified_ratio,
        delta_critical,
        delta_high,
        delta_check_pass_rate,
        new_blocking_titles,
        resolved_titles,
        regressed,
    }
}

fn letter_grade(score: f32) -> String {
    if score >= 92.0 {
        "A".into()
    } else if score >= 82.0 {
        "B".into()
    } else if score >= 70.0 {
        "C".into()
    } else if score >= 55.0 {
        "D".into()
    } else {
        "F".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_finding(title: &str, severity: Severity, status: FindingStatus) -> Finding {
        let now = Utc::now();
        Finding {
            id: FindingId::new(),
            project_id: ProjectId::new(),
            run_id: RunId::new(),
            cycle: Some(1),
            title: title.into(),
            severity,
            status,
            surface: None,
            state_fingerprint: None,
            module: None,
            source: "judge".into(),
            description: String::new(),
            repro: vec![],
            evidence: vec![],
            judge: None,
            flake: None,
            claim_ids: vec![],
            owner_hint: None,
            created_at: now,
            updated_at: now,
        }
    }

    #[test]
    fn letter_grade_boundaries_are_monotonic() {
        assert_eq!(letter_grade(95.0), "A");
        assert_eq!(letter_grade(92.0), "A");
        assert_eq!(letter_grade(85.0), "B");
        assert_eq!(letter_grade(72.0), "C");
        assert_eq!(letter_grade(60.0), "D");
        assert_eq!(letter_grade(54.9), "F");
        assert_eq!(letter_grade(0.0), "F");
    }

    #[test]
    fn empty_or_untestable_cube_returns_na_instead_of_vacuous_a() {
        let (cells, score, grade, insuff) = score_cells(BTreeMap::new());
        assert!(cells.is_empty());
        assert_eq!(score, 0.0);
        assert_eq!(grade, "N/A");
        assert!(insuff);

        let mut map = BTreeMap::new();
        map.insert(
            ("web".into(), "surface".into(), "UX".into()),
            CellAcc {
                checks_untestable: 5,
                ..Default::default()
            },
        );
        let (cells2, score2, grade2, insuff2) = score_cells(map);
        assert_eq!(cells2.len(), 1);
        assert_eq!(cells2[0].checks_untestable, 5);
        assert_eq!(cells2[0].checks_failed, 0);
        assert_eq!(cells2[0].grade, "N/A");
        assert_eq!(score2, 0.0);
        assert_eq!(grade2, "N/A");
        assert!(insuff2);
    }

    #[test]
    fn baseline_diff_detects_new_blocking_regressions_and_ignores_waived_or_fixed() {
        let base_id = RunId::new();
        let prev_m = GateMetrics {
            verified_ratio: 0.8,
            findings_critical: 0,
            findings_high: 1,
            check_pass_rate: 0.95,
            ..Default::default()
        };
        let cur_m = GateMetrics {
            verified_ratio: 0.8,
            findings_critical: 1,
            findings_high: 1,
            check_pass_rate: 0.94,
            ..Default::default()
        };

        let prev_findings = vec![
            mk_finding("Old high issue", Severity::High, FindingStatus::Confirmed),
            mk_finding("Resolved high issue", Severity::High, FindingStatus::Confirmed),
        ];
        let cur_findings = vec![
            mk_finding("Old high issue", Severity::High, FindingStatus::Confirmed),
            mk_finding("New critical bypass", Severity::Critical, FindingStatus::Confirmed),
            mk_finding("Waived critical noise", Severity::Critical, FindingStatus::Waived),
            mk_finding("Fixed critical bug", Severity::Critical, FindingStatus::Fixed),
        ];

        let diff = calculate_baseline_diff(
            base_id,
            "baseline-v1".into(),
            true,
            &cur_m,
            &prev_m,
            &cur_findings,
            &prev_findings,
        );
        assert!(diff.is_pinned);
        assert!(diff.regressed);
        assert_eq!(diff.delta_critical, 1);
        assert_eq!(diff.delta_high, 0);
        assert_eq!(diff.new_blocking_titles, vec!["New critical bypass"]);
        assert_eq!(diff.resolved_titles, vec!["Resolved high issue"]);
    }

    #[test]
    fn baseline_diff_flags_check_pass_rate_drop_even_without_new_findings() {
        let prev_m = GateMetrics {
            check_pass_rate: 0.95,
            ..Default::default()
        };
        let cur_m = GateMetrics {
            check_pass_rate: 0.85,
            ..Default::default()
        };
        let diff = calculate_baseline_diff(
            RunId::new(),
            "prev".into(),
            false,
            &cur_m,
            &prev_m,
            &[],
            &[],
        );
        assert!(!diff.is_pinned);
        assert!(diff.regressed);
    }

    #[test]
    fn default_gate_thresholds_block_any_critical_finding() {
        let th = GateThresholds::default();
        assert_eq!(th.max_critical, 0);
        assert!(th.min_verified_ratio > 0.0);
    }
}
