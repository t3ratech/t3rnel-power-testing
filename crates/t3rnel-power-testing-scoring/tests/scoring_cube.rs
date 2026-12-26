use chrono::Utc;
use t3rnel_power_testing_core::*;
use t3rnel_power_testing_scoring::*;
use t3rnel_power_testing_store::{self as store, ProjectConfig, Store};

fn sample_finding(project_id: ProjectId, run_id: RunId, title: &str, severity: Severity) -> Finding {
    Finding {
        id: FindingId::new(),
        project_id,
        run_id,
        cycle: Some(1),
        title: title.into(),
        description: "desc".into(),
        severity,
        status: FindingStatus::Confirmed,
        source: "API-004".into(),
        surface: None,
        state_fingerprint: None,
        repro: vec!["GET /api/admin".into()],
        evidence: vec![],
        judge: None,
        flake: None,
        module: Some("api".into()),
        claim_ids: vec![],
        owner_hint: None,
        created_at: Utc::now(),
        updated_at: Utc::now(),
    }
}

#[test]
fn pure_baseline_diff_detects_pinned_regression_and_resolution() {
    let pid = ProjectId::new();
    let base_id = RunId::new();
    let cand_id = RunId::new();

    let prev_m = GateMetrics {
        findings_critical: 0,
        findings_high: 0,
        verified_ratio: 0.9,
        check_pass_rate: 1.0,
        ..Default::default()
    };
    let cur_m = GateMetrics {
        findings_critical: 1,
        findings_high: 0,
        verified_ratio: 0.8,
        check_pass_rate: 0.9,
        ..Default::default()
    };

    let prev_findings = vec![sample_finding(pid, base_id, "Old minor bug", Severity::High)];
    let cur_findings = vec![sample_finding(pid, cand_id, "Critical auth bypass", Severity::Critical)];

    let diff = calculate_baseline_diff(
        base_id,
        "v1-baseline".into(),
        true,
        &cur_m,
        &prev_m,
        &cur_findings,
        &prev_findings,
    );
    assert!(diff.is_pinned);
    assert!(diff.regressed);
    assert_eq!(diff.delta_critical, 1);
    assert_eq!(diff.new_blocking_titles, vec!["Critical auth bypass"]);
    assert_eq!(diff.resolved_titles, vec!["Old minor bug"]);
}

#[tokio::test]
async fn scoring_cube_waiver_and_pinned_baseline_diff() {
    let Ok(url) = std::env::var("T3PT_TEST_DATABASE_URL").or_else(|_| std::env::var("DATABASE_URL"))
    else {
        return;
    };
    let st = Store::connect(&url).await.unwrap();
    let proj = store::projects::create(&st, "bugzoo-proj", "test", &ProjectConfig::default())
        .await
        .unwrap();

    let r1 = store::runs::create(
        &st,
        &store::runs::NewRun {
            project_id: proj.id,
            name: "baseline".into(),
            max_cycles: 1,
            config: serde_json::json!({}),
        },
    )
    .await
    .unwrap();
    store::runs::set_state(&st, r1.id, RunState::Gated, Some(1))
        .await
        .unwrap();
    store::projects::pin_baseline(&st, proj.id, Some(r1.id))
        .await
        .unwrap();

    let r2 = store::runs::create(
        &st,
        &store::runs::NewRun {
            project_id: proj.id,
            name: "candidate".into(),
            max_cycles: 1,
            config: serde_json::json!({}),
        },
    )
    .await
    .unwrap();
    store::runs::set_state(&st, r2.id, RunState::Running, Some(1))
        .await
        .unwrap();

    let finding = sample_finding(proj.id, r2.id, "Critical auth bypass", Severity::Critical);
    store::findings::upsert(&st, &finding).await.unwrap();

    let report_before = evaluate(&st, r2.id, proj.id, 1, &GateThresholds::default())
        .await
        .unwrap();
    assert!(!report_before.passed);
    assert_eq!(report_before.metrics.findings_critical, 1);

    let cube = compute_rating_cube(&st, proj.id, Some(r2.id)).await.unwrap();
    let diff = cube.baseline_diff.as_ref().unwrap();
    assert!(diff.regressed);
    assert!(diff.is_pinned);
    assert_eq!(diff.baseline_run_id, r1.id);

    // Apply waiver and confirm gate clears critical blocker
    apply_waiver(&st, finding.id, "Temporary internal endpoint behind VPN", "qa-lead")
        .await
        .unwrap();
    let report_after = evaluate(&st, r2.id, proj.id, 1, &GateThresholds::default())
        .await
        .unwrap();
    assert!(report_after.passed);
    assert_eq!(report_after.metrics.waived_count, 1);
    assert_eq!(report_after.metrics.findings_critical, 0);
}
