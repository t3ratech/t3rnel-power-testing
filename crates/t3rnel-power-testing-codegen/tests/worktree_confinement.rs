use chrono::Utc;
use std::path::PathBuf;
use t3rnel_power_testing_codegen::{emit, worktree, EmitInput};
use t3rnel_power_testing_core::*;

#[test]
fn path_confinement_blocks_traversal_workflows_and_manifests() {
    assert!(worktree::validate_test_path(std::path::Path::new("tests/auth.spec.ts")).is_ok());
    assert!(worktree::validate_test_path(std::path::Path::new(".maestro/login.yaml")).is_ok());

    assert!(worktree::validate_test_path(std::path::Path::new("../escape.spec.ts")).is_err());
    assert!(worktree::validate_test_path(std::path::Path::new(".github/workflows/pwn.yml")).is_err());
    assert!(worktree::validate_test_path(std::path::Path::new("tests/package.json")).is_err());
    assert!(worktree::validate_test_path(std::path::Path::new("tests/config.yaml")).is_err());
    assert!(worktree::validate_test_path(std::path::Path::new("/abs/path.spec.ts")).is_err());
}

#[cfg(unix)]
#[test]
fn symlink_escape_is_blocked_on_write() {
    let base = std::env::temp_dir().join(format!("t3pt-wt-sym-{}", uuid::Uuid::now_v7()));
    let outside = std::env::temp_dir().join(format!("t3pt-wt-out-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&base).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, base.join("tests")).unwrap();

    let handle = worktree::WorktreeHandle {
        repo_root: base.clone(),
        worktree_dir: base.clone(),
        branch: "t3pt/tests/test".into(),
        is_git_worktree: false,
    };
    let res = worktree::write_confined_and_commit(
        &handle,
        &[(
            PathBuf::from("tests/evil.spec.ts"),
            "expect(1).toBe(2);".into(),
        )],
        "test",
        false,
    );
    assert!(res.is_err());

    let _ = std::fs::remove_dir_all(&base);
    let _ = std::fs::remove_dir_all(&outside);
}

#[test]
fn secret_scan_aborts_on_literals_and_never_echoes_secret() {
    let secret = "sk_live_0123456789abcdef01234567";
    let hits = worktree::scan_text_for_secrets(secret);
    assert!(!hits.is_empty());
    assert!(!hits[0].contains(secret));
}

#[test]
fn non_ascii_uppercase_click_does_not_panic() {
    let j = Journey {
        id: JourneyId::new(),
        project_id: ProjectId::new(),
        name: "unicode-click".into(),
        claim_ids: vec![],
        personas: vec![],
        steps: vec![JourneyStep {
            id: "s1".into(),
            hop: HopKind::Ui {
                surface: SurfaceId::new(),
                persona: None,
                goal: "click button".into(),
                max_steps: None,
            },
            assert_layers: vec![],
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
            step_id: "s1".into(),
            hop: "ui".into(),
            ok: true,
            observation_id: None,
            detail: Some("CLICK \u{0130}stanbul".into()),
            duration_ms: 10,
        }],
        observations: vec![],
        seq_range: (0, 0),
        verified: true,
        failure: None,
    };
    let files = emit(&EmitInput {
        journey: j,
        trace,
        framework: EmitterKind::Playwright,
        repo_root: PathBuf::from("."),
        out_dir: PathBuf::from("tests"),
        base_url: "https://example.com".into(),
    })
    .unwrap();
    assert!(files[0].content.contains("İstanbul") || files[0].content.contains("\\u{130}") || files[0].content.contains("\u{0130}stanbul"));
}
