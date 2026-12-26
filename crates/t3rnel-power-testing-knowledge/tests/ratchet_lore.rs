use chrono::Utc;
use t3rnel_power_testing_core::*;
use t3rnel_power_testing_knowledge::*;

#[test]
fn ratchet_blocks_weakening_and_allows_strengthening() {
    let weak = validate_never_weaken(
        "Relax rules",
        "We should skip check A11Y-001 on staging builds.",
        None,
    );
    assert!(!weak.allowed);
    assert_eq!(weak.status, PromotionStatus::RejectedByRatchet);

    let strong = validate_never_weaken(
        "Check Arabic RTL layout",
        "Assert dir=\"rtl\" on html root for Arabic and Hebrew locales during journey verification.",
        None,
    );
    assert!(strong.allowed);
    assert_eq!(strong.status, PromotionStatus::Proposed);
}

#[test]
fn lorekeeper_mines_confirmed_and_flaky_findings() {
    let run_id = RunId::new();
    let f = Finding {
        id: FindingId::new(),
        project_id: ProjectId::new(),
        run_id,
        cycle: Some(1),
        title: "Admin route lacks auth".into(),
        description: "Anonymous GET /api/admin returns 200".into(),
        severity: Severity::Critical,
        status: FindingStatus::Confirmed,
        source: "API-004".into(),
        surface: None,
        state_fingerprint: None,
        repro: vec!["GET /api/admin".into()],
        evidence: vec![],
        judge: None,
        flake: None,
        module: Some("auth".into()),
        claim_ids: vec![],
        owner_hint: None,
        created_at: Utc::now(),
        updated_at: Utc::now(),
    };
    let mined = mine_from_run(run_id, &[f], None);
    assert_eq!(mined.len(), 1);
    assert!(mined[0].body_markdown.contains("kind: experience"));
    assert!(mined[0].body_markdown.contains("Admin route lacks auth"));
}
