use chrono::Utc;
use std::path::{Path, PathBuf};
use t3rnel_power_testing_codeindex::CodeIndex;
use t3rnel_power_testing_codegen::*;
use t3rnel_power_testing_core::*;

#[test]
fn emit_lint_confinement_and_sabotage() {
    let j = Journey {
        id: JourneyId::new(),
        project_id: ProjectId::new(),
        name: "checkout-happy".into(),
        claim_ids: vec![],
        personas: vec![],
        steps: vec![JourneyStep {
            id: "api-health".into(),
            hop: HopKind::Api {
                method: "GET".into(),
                path: "/api/health".into(),
                body: None,
                persona: None,
                headers: Default::default(),
            },
            assert_layers: vec![AssertLayer::Api],
            note: None,
        }],
        variant: "happy".into(),
        repeat: 1,
        cleanup: vec![],
        intent: None,
        created_at: Utc::now(),
        updated_at: Utc::now(),
    };
    let trace = VerifiedTrace {
        journey_id: Some(j.id),
        run_id: RunId::new(),
        context_id: ContextId::new(),
        steps: vec![TraceStep {
            step_id: "api-health".into(),
            hop: "api".into(),
            ok: true,
            observation_id: None,
            detail: Some("status=200".into()),
            duration_ms: 12,
        }],
        observations: vec![],
        seq_range: (1, 2),
        verified: true,
        failure: None,
    };

    let emitted = emit(&EmitInput {
        journey: j,
        trace,
        framework: EmitterKind::Playwright,
        repo_root: PathBuf::from("."),
        out_dir: PathBuf::from("tests/e2e"),
        base_url: "http://127.0.0.1:3000".into(),
    })
    .unwrap();
    assert_eq!(emitted.len(), 1);

    let lint = lint_generated_test(&emitted[0].content);
    assert!(lint.passed, "expected lint pass, got: {:?}", lint.errors);

    let sabotage = sabotage_verify_source("checkout-happy", &emitted[0].content);
    assert!(sabotage.passed, "expected sabotage pass: {}", sabotage.summary);

    // Vacuity rejection check
    let vacuous = "test('empty', () => { expect(true).toBe(true); });";
    let bad_lint = lint_generated_test(vacuous);
    assert!(!bad_lint.passed);
    let bad_sabotage = sabotage_verify_source("vacuous", vacuous);
    assert!(!bad_sabotage.passed);

    // Path confinement check
    assert!(validate_test_path(Path::new("tests/e2e/foo.spec.ts")).is_ok());
    assert!(validate_test_path(Path::new("../src/main.rs")).is_err());
    assert!(validate_test_path(Path::new("src/handler.rs")).is_err());
}

#[test]
fn mender_builds_non_autocommitted_proposal() {
    let f = Finding {
        id: FindingId::new(),
        project_id: ProjectId::new(),
        run_id: RunId::new(),
        cycle: Some(1),
        title: "Image lacks alt text".into(),
        description: "Missing alt attribute".into(),
        severity: Severity::High,
        status: FindingStatus::Confirmed,
        source: "A11Y-001".into(),
        surface: None,
        state_fingerprint: None,
        repro: vec!["GET /".into()],
        evidence: vec![],
        judge: None,
        flake: None,
        module: None,
        claim_ids: vec![],
        owner_hint: None,
        created_at: Utc::now(),
        updated_at: Utc::now(),
    };
    let proposal = propose_fix(&f, &CodeIndex::default(), Path::new("."));
    assert!(!proposal.auto_applied);
    assert!(proposal.unified_diff.contains("alt="));
}
