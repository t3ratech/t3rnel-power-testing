use t3rnel_power_testing_checks::{battery, catalogue, run_check, CheckContext, Registry};
use t3rnel_power_testing_core::{BuildIdentity, CheckKind, ClaimVerdict, Observation, ObservationId, ObservationSummary, RunId, SurfaceId};

#[test]
fn appendix_b_battery_covers_all_adversarial_classes() {
    let cases = battery::input_battery();
    assert!(cases.len() >= 25);
    assert!(cases.iter().any(|c| c.category == battery::BatteryCategory::EmptyWhitespace));
    assert!(cases.iter().any(|c| c.category == battery::BatteryCategory::InjectionProbes));
    assert!(cases.iter().any(|c| c.category == battery::BatteryCategory::UnicodeAndRtl));
}

#[test]
fn deterministic_checks_cover_all_catalogue_families() {
    let defs = catalogue();
    let _reg = Registry::new();
    let det: Vec<_> = defs.into_iter().filter(|d| d.kind == CheckKind::Deterministic).collect();
    assert!(det.len() >= 24);

    let mut ctx = CheckContext::new();
    ctx.observation = Some(Observation {
        id: ObservationId::new(),
        run_id: RunId::new(),
        surface_id: SurfaceId::new(),
        url: "https://example.com/home".into(),
        state_fingerprint: "fp1".into(),
        persona: None,
        theme: None,
        locale: Some("en".into()),
        viewport: None,
        build: BuildIdentity::default(),
        artefacts: vec![],
        summary: ObservationSummary {
            title: Some("Example App".into()),
            headings: vec!["Dashboard".into()],
            landmark_roles: vec!["main".into()],
            interactive_count: 2,
            console_errors: 0,
            failed_requests: 0,
            notes: vec![],
        },
        captured_at: chrono::Utc::now(),
    });
    ctx.artefacts.insert(
        "dom_compressed".into(),
        r#"<html lang="en"><head><meta name="description" content="desc"><meta property="og:title" content="t"><meta property="og:description" content="d"></head><body><main><h1>Dashboard</h1><img src="/logo.png" alt="Logo"><label for="q">Query</label><input id="q"><button aria-label="Go">Go</button><a href="/privacy">Privacy</a><a href="/terms">Terms</a></main></body></html>"#.into(),
    );
    ctx.artefacts.insert(
        "response_headers".into(),
        "x-content-type-options: nosniff\ncontent-security-policy: default-src 'self'\nx-frame-options: DENY".into(),
    );
    ctx.artefacts.insert(
        "network_summary".into(),
        r#"{"p95_ms": 120}"#.into(),
    );
    ctx.artefacts.insert(
        "timing".into(),
        r#"{"lcp_ms": 900, "cls": 0.01, "tbt_ms": 40, "horizontal_overflow_px": 0}"#.into(),
    );
    ctx.artefacts.insert(
        "api_response".into(),
        r#"{"ok": true, "anon_protected_status": 401}"#.into(),
    );

    for d in &det {
        let res = run_check(d, &ctx);
        assert_ne!(
            res.verdict,
            ClaimVerdict::Violated,
            "clean synthetic fixture should pass check {}: {}",
            d.id.0,
            res.detail
        );
    }
}

#[test]
fn ordinary_words_about_the_future_are_not_placeholder_text() {
    let defs = catalogue();
    let def = defs.iter().find(|d| d.id.0 == "PRES-002").expect("PRES-002 is in the catalogue");
    let verdict = |words: &str| {
        let mut ctx = CheckContext::new();
        ctx.artefacts.insert("dom_compressed".into(), format!("<html><body><p>{words}</p></body></html>"));
        run_check(def, &ctx).verdict
    };
    assert_ne!(verdict("More payment methods are coming soon"), ClaimVerdict::Violated);
    assert_eq!(verdict("Lorem ipsum dolor sit amet"), ClaimVerdict::Violated);
}

#[test]
fn what_lives_in_an_unread_head_is_not_judged() {
    let mut ctx = CheckContext::new();
    ctx.artefacts.insert(
        "dom_compressed".into(),
        r#"<html data-head="unseen"><head><title>App</title></head><body><main><h1>App</h1></main></body></html>"#.into(),
    );
    let defs = catalogue();
    for id in ["SEO-001", "SEO-002", "SEO-003", "A11Y-007"] {
        let def = defs.iter().find(|d| d.id.0 == id).unwrap();
        let res = run_check(def, &ctx);
        assert_eq!(res.verdict, ClaimVerdict::Untestable, "{id}: {}", res.detail);
    }
}
