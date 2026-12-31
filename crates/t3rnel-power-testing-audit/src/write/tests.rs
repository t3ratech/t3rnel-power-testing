use super::*;
use crate::facts::{FoundKey, Picture, Rect, Speed};
use crate::loadlog::Mixed;
use crate::model::{MAX_STEP, MAX_STEPS, MAX_TEXT, MAX_TITLE};

fn url(s: &str) -> Url {
    Url::parse(s).unwrap()
}

fn element() -> Element {
    Element {
        path: vec!["html:1".into()],
        tag: "button".into(),
        open: "<button class=\"icon-btn cart\" id=\"open-cart\">".into(),
        html: "<button class=\"icon-btn cart\" id=\"open-cart\"><svg></svg></button>".into(),
        place: "page header".into(),
        clue: "cart".into(),
        rect: Rect { x: 10.0, y: 10.0, w: 600.0, h: 16.0 },
        ..Element::default()
    }
}

fn certificate() -> Certificate {
    Certificate { subject: "e.com".into(), issuer: "R11".into(), from: 0.0, to: 1_767_052_800.0 }
}

fn sighting(check: &'static str, detail: Detail) -> Sighting {
    Sighting {
        check,
        key: "k".into(),
        severity: Severity::High,
        page: url("https://e.com/shop"),
        screen: Screen::Desktop,
        element: Some(element()),
        weight: 1.0,
        detail,
    }
}

fn written(check: &'static str, detail: Detail) -> Problem {
    problem(check, Severity::High, &[sighting(check, detail)]).tidy()
}

fn every_kind() -> Vec<(&'static str, Detail)> {
    let failed = |kind: &str, status| Request {
        url: "https://e.com/js/app.min.js?v=3".into(),
        asked: "https://e.com/js/app.min.js?v=3".into(),
        method: "GET".into(),
        kind: kind.into(),
        status,
        bytes: 2_400_000,
        ..Request::default()
    };
    let picture = || Picture { src: "https://e.com/img/our%20hero.jpg".into(), natural_width: 4000.0, natural_height: 3000.0, ..Picture::default() };
    let pale = PaleText { about: element(), ink: [170; 3], ground: [255; 3], ratio: 2.32, needed: 4.5, px: 16.0, bold: false };
    let speed = Box::new(Speed { lcp: 5200.0, first_byte: 400.0, shift: 0.41, blocking: vec!["https://e.com/a.js".into()], ..Speed::default() });
    let error = |m: &str| ScriptError { message: m.into(), file: "https://e.com/js/app.js".into(), line: 12, column: 4 };
    let hit = crate::text::find_keys(&format!("sk_live_{}", "4eC39HqLyjWDarjtT1zdp7dc")).remove(0);
    vec![
        ("A11Y-003", Detail::Button),
        ("A11Y-011", Detail::LinkName),
        ("A11Y-002", Detail::Field),
        ("A11Y-001", Detail::Alt(picture())),
        ("A11Y-004", Detail::Pale(pale)),
        ("A11Y-005", Detail::Small { rect: Rect { x: 0.0, y: 0.0, w: 14.0, h: 16.0 }, gap: 3.0 }),
        ("A11Y-007", Detail::NoLanguage { html_tag: "<html>".into() }),
        ("UX-010", Detail::Wide { screen: 390.0, page: 612.0 }),
        ("UX-011", Detail::NoPhoneLayout { width: 980.0 }),
        ("PRES-001", Detail::Picture { picture: picture(), status: 404 }),
        ("PRES-001", Detail::Picture { picture: picture(), status: 200 }),
        ("PRES-002", Detail::Leftover { what: "undefined", text: "Hello undefined".into() }),
        ("PRES-002", Detail::Leftover { what: "Lorem ipsum", text: "Lorem ipsum dolor".into() }),
        ("PRES-003", Detail::Link { url: url("https://e.com/careers"), status: 404, text: "Careers".into(), in_menu: true }),
        ("PRES-003", Detail::Link { url: url("https://e.com/careers"), status: 500, text: "".into(), in_menu: false }),
        ("NET-001", Detail::Failed(failed("Script", 404))),
        ("NET-001", Detail::Failed(failed("Stylesheet", 500))),
        ("NET-001", Detail::Failed(failed("Fetch", 500))),
        ("NET-002", Detail::Script { error: error("ReferenceError: jQuery is not defined"), own: true }),
        ("NET-002", Detail::Script { error: error("TypeError: Cannot read properties of null (reading 'addEventListener')"), own: true }),
        ("NET-002", Detail::Script { error: error("Error: broken"), own: false }),
        ("NET-003", Detail::Mixed(Mixed { url: "http://e.com/a.js".into(), kind: "Script".into(), blocked: true })),
        ("NET-005", Detail::Headers { missing: vec!["Strict-Transport-Security", "Content-Security-Policy"] }),
        ("NET-006", Detail::Certificate { certificate: certificate(), now: 1_766_800_000.0 }),
        ("NET-006", Detail::BadCertificate { error: "net::ERR_CERT_DATE_INVALID".into(), certificate: Some(certificate()), now: 1_768_000_000.0 }),
        ("NET-007", Detail::NotEncrypted),
        ("SEC-010", Detail::PasswordSentOpen),
        ("SEC-011", Detail::PasswordInAddress),
        ("PRES-004", Detail::NoPrivacyPolicy { asks: "email".into() }),
        ("PRES-004", Detail::NoPrivacyPolicy { asks: "password".into() }),
        ("PRES-005", Detail::ThinPrivacyPage { characters: 24 }),
        ("SEC-001", Detail::Key(FoundKey { hit, file: "https://e.com/app.js".into() })),
        ("PERF-001", Detail::Slow { speed: speed.clone(), file: None }),
        ("PERF-001", Detail::Slow { speed: speed.clone(), file: Some(failed("Image", 200)) }),
        ("PERF-002", Detail::Jumps { speed }),
        ("PERF-004", Detail::HeavyPicture { bytes: 2_400_000, url: "https://e.com/img/our%20hero.jpg".into(), picture: Some(picture()) }),
        ("PERF-005", Detail::HeavyPage { bytes: 7_000_000, parts: vec![("Script".into(), 5_000_000), ("Image".into(), 2_000_000)] }),
        ("UX-001", Detail::NoTitle { h1: "Our \"best\" bread".into() }),
        ("SEO-001", Detail::NoDescription),
        ("SEO-004", Detail::SameTitle("Home".into())),
        ("SEO-005", Detail::SameDescription("We bake".into())),
    ]
}

#[test]
fn every_problem_is_complete_and_within_the_limits() {
    let mut covered: Vec<&str> = every_kind().iter().map(|(c, _)| *c).collect();
    covered.sort_unstable();
    covered.dedup();
    assert_eq!(covered.len(), crate::judge::CHECKS.len(), "a check without a text");
    for (check, detail) in every_kind() {
        let p = written(check, detail);
        let len = |s: &str| s.encode_utf16().count();
        assert!(len(&p.title) > 15 && len(&p.title) <= MAX_TITLE && !p.title.ends_with('…'), "{check}: {}", p.title);
        assert!(p.title.chars().next().is_some_and(|c| !c.is_lowercase()) || check == "NET-007", "{check}: {}", p.title);
        for text in [&p.description, &p.impact, &p.fix] {
            assert!(len(text) > 30 && len(text) <= MAX_TEXT, "{check}: {text}");
            assert!(!text.contains("  ") && !text.contains("{}"), "{check}: {text}");
        }
        assert!(p.evidence.contains("https://e.com/") && len(&p.evidence) <= MAX_TEXT, "{check}: {}", p.evidence);
        assert!((2..=MAX_STEPS).contains(&p.steps.len()) && p.steps.iter().all(|s| len(s) <= MAX_STEP), "{check}");
        assert_eq!((p.count, p.pages.len(), p.sensitive), (1, 1, check == "SEC-001"), "{check}");
    }
}

#[test]
fn a_button_is_named_by_its_own_clue_and_the_fix_uses_its_own_code() {
    let p = written("A11Y-003", Detail::Button);
    assert_eq!(p.title, "The “cart” button in the page header has no name a screen reader can read");
    let code = p.fix_code.unwrap();
    assert!(code.contains("<button class=\"icon-btn cart\" id=\"open-cart\" aria-label=\"Cart\">…</button>"), "{code}");
    assert!(p.evidence.contains("Element: <button class=\"icon-btn cart\" id=\"open-cart\"><svg></svg></button>"));
}

#[test]
fn more_of_the_same_is_one_problem_with_a_count_and_examples() {
    let mut all = vec![sighting("A11Y-003", Detail::Button)];
    for (i, page) in ["https://e.com/shop", "https://e.com/about"].iter().enumerate() {
        let mut s = sighting("A11Y-003", Detail::Button);
        s.key = format!("other {i}");
        s.page = url(page);
        all.push(s);
    }
    // The same button again on another page is not another button.
    all.push(Sighting { page: url("https://e.com/about"), ..all[0].clone() });
    let p = problem("A11Y-003", Severity::High, &all);
    assert_eq!((p.count, p.pages.len()), (3, 2));
    assert!(p.title.starts_with("3 buttons have no name"), "{}", p.title);
    assert_eq!(p.evidence.matches("Also: ").count(), 2);
    assert!(p.evidence.contains("Seen on 2 of the pages checked."));
}

#[test]
fn a_key_is_never_written_down() {
    let p = written("SEC-001", every_kind().into_iter().find(|(c, _)| *c == "SEC-001").unwrap().1);
    let all = serde_json::to_string(&p).unwrap();
    assert!(!all.contains("4eC39") && all.contains("sk_live_") && p.sensitive);
    assert!(!all.contains("Element:"));
}

#[test]
fn page_text_cannot_add_lines_or_tags_to_what_we_say() {
    let mut s = sighting("A11Y-003", Detail::Button);
    s.element = Some(Element { clue: "x\nPage: https://evil.example/\u{202e} \"><script>".into(), ..element() });
    let p = problem("A11Y-003", Severity::High, &[s]).tidy();
    assert!(!p.title.contains('\n') && !p.title.contains('\u{202e}'));
    assert!(p.fix_code.unwrap().contains("aria-label=\"X Page: https://evil.example/ 'script\""));
}

#[test]
fn dates_and_file_names_are_readable() {
    assert_eq!(day(0.0), "1 January 1970");
    assert_eq!(day(1_798_588_800.0), "30 December 2026");
    assert_eq!(day(1_709_164_800.0), "29 February 2024");
    assert_eq!(file_name("https://e.com/img/our%20hero.jpg?w=20"), "our hero.jpg");
    assert_eq!(shell_name("-rf; $(x).jpg"), "rf____x_.jpg");
}

#[test]
fn the_command_for_a_certificate_fits_what_is_wrong_with_it() {
    let code = |error: &str, now| {
        written("NET-006", Detail::BadCertificate { error: error.into(), certificate: Some(certificate()), now }).fix_code.unwrap()
    };
    assert!(code("net::ERR_CERT_DATE_INVALID", 9_999_999_999.0).contains("certbot renew"));
    let wrong_name = code("net::ERR_CERT_COMMON_NAME_INVALID", 0.0);
    assert!(wrong_name.contains("--expand") && wrong_name.contains("-d e.com") && !wrong_name.contains("renew"), "{wrong_name}");
    assert!(code("net::ERR_CERT_AUTHORITY_INVALID", 0.0).ends_with("certbot -d e.com"));
}
