use super::*;
use crate::facts::{Control, FormField, Nameless, Page, PageLink, Suspect, Wide};
use std::collections::HashMap;

const DAY: f64 = 86_400.0;

/// A page with nothing wrong with it.
pub fn clean_load(screen: Screen) -> Load {
    let headers = [
        ("strict-transport-security", "max-age=31536000"),
        ("content-security-policy", "default-src 'self'; frame-ancestors 'none'"),
        ("x-content-type-options", "nosniff"),
    ];
    Load {
        url: Url::parse("https://e.com/").unwrap(),
        screen,
        status: 200,
        headers: headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        page: Page {
            title: "Bakery".into(),
            description: Some("Bread".into()),
            viewport: Some("width=device-width, initial-scale=1".into()),
            lang: "en".into(),
            html_tag: "<html lang=\"en\">".into(),
            text: "We bake bread. ".repeat(30),
            wide: Wide { screen: 390.0, page: 390.0, culprits: vec![] },
            links: vec![PageLink::default()],
            ..Page::default()
        },
        speed: Speed { lcp: 900.0, shift: 0.01, ..Speed::default() },
        nameless: vec![],
        pale: vec![],
        keys: vec![],
        requests: vec![],
        errors: vec![],
        mixed: vec![],
        certificate: Some(Certificate { from: now() - 30.0 * DAY, to: now() + 60.0 * DAY, ..Certificate::default() }),
    }
}

fn judged(load: &Load) -> Vec<&'static str> {
    let site = Site::new(&load.url);
    let mut ids: Vec<_> = page(load, &site, true).into_iter().map(|s| s.check).collect();
    ids.dedup();
    ids
}

fn element(tag: &str) -> Element {
    Element {
        path: vec![format!("html:1>body:1>{tag}:1")],
        tag: tag.into(),
        open: format!("<{tag}>"),
        shown: true,
        rect: Rect { x: 0.0, y: 0.0, w: 100.0, h: 100.0 },
        ..Element::default()
    }
}

fn request(url: &str, kind: &str, status: u16) -> Request {
    Request { url: url.into(), asked: url.into(), kind: kind.into(), status, done: true, mime: "text/html".into(), ..Request::default() }
}

fn asks_for(kind: &str, method: &str, action: &str) -> Load {
    let mut load = clean_load(Screen::Desktop);
    load.page.forms = vec![FormField { kind: kind.into(), method: method.into(), action: action.into(), about: element("input") }];
    load.page.links = vec![PageLink { url: "https://e.com/privacy".into(), ..PageLink::default() }];
    load
}

#[test]
fn a_password_that_travels_openly_or_lands_in_the_address_is_found() {
    assert!(judged(&asks_for("password", "post", "https://e.com/in")).is_empty());
    assert_eq!(judged(&asks_for("password", "post", "http://e.com/in")), ["SEC-010"]);
    assert_eq!(judged(&asks_for("password", "get", "https://e.com/in")), ["SEC-011"]);
    // Sent by a script: the form says nothing about where the password goes.
    assert!(judged(&asks_for("password", "get", "")).is_empty());
    assert!(judged(&asks_for("email", "get", "http://e.com/in")).is_empty());
}

#[test]
fn asking_for_details_without_a_word_on_privacy_is_found() {
    let mut load = asks_for("email", "post", "https://e.com/in");
    load.page.links = vec![PageLink::default()];
    assert_eq!(judged(&load), ["PRES-004"]);
    load.page.text.push_str("Read our Privacy notice.");
    assert!(judged(&load).is_empty());
}

#[test]
fn a_privacy_page_with_hardly_any_text_is_found() {
    let mut load = clean_load(Screen::Desktop);
    load.url = Url::parse("https://e.com/privacy").unwrap();
    assert!(judged(&load).is_empty(), "450 characters is enough not to be called empty");
    load.page.text = "We respect your privacy.".into();
    assert_eq!(judged(&load), ["PRES-005"]);
}

#[test]
fn a_good_page_gives_nothing_on_either_screen() {
    for screen in [Screen::Desktop, Screen::Phone] {
        assert!(judged(&clean_load(screen)).is_empty());
    }
}

#[test]
fn every_check_is_in_the_table_once_and_reused_ids_are_in_the_catalogue() {
    const NEW: &[&str] = &["NET-007", "PERF-004", "PERF-005", "A11Y-011", "SEO-004", "SEO-005", "UX-011", "SEC-010", "SEC-011", "PRES-004", "PRES-005"];
    let mut ids: Vec<_> = CHECKS.iter().map(|c| c.id).collect();
    ids.sort_unstable();
    let all = ids.len();
    ids.dedup();
    assert_eq!(ids.len(), all);
    for id in ids {
        let known = t3rnel_power_testing_checks::catalogue::get(id).is_some();
        assert_eq!(known, !NEW.contains(&id), "{id}");
    }
}

#[test]
fn errors_of_the_sites_own_scripts_are_high_and_noise_is_ignored() {
    let mut load = clean_load(Screen::Desktop);
    let error = |message: &str, file: &str| ScriptError { message: message.into(), file: file.into(), line: 3, column: 1 };
    load.errors = vec![error("TypeError: x is null", "https://e.com/app.js"), error("Error: ads", "https://ads.example/a.js")];
    let found = page(&load, &Site::new(&load.url), false);
    assert_eq!(found.iter().map(|s| s.severity).collect::<Vec<_>>(), [Severity::High, Severity::Medium]);
    load.errors = vec![
        error("NotAllowedError: play() failed", "https://e.com/app.js"),
        error("TypeError: Failed to fetch", "https://e.com/app.js"),
        error("ReferenceError: x is not defined", "chrome-extension://abc/x.js"),
        error("SecurityError: WebSocket", "https://e.com/app.js"),
    ];
    assert!(judged(&load).is_empty());
    // A script we stopped ourselves explains whatever breaks after it.
    load.errors = vec![error("ReferenceError: $ is not defined", "https://e.com/app.js")];
    assert_eq!(judged(&load), ["NET-002"]);
    load.requests = vec![Request { ours: true, ..request("https://cdn.example:8443/jquery.js", "Script", 0) }];
    assert!(judged(&load).is_empty());
}

#[test]
fn an_error_has_the_same_key_when_only_numbers_differ() {
    let mut load = clean_load(Screen::Desktop);
    let key = |load: &Load| page(load, &Site::new(&load.url), false)[0].key.clone();
    load.errors = vec![ScriptError { message: "Error 17: id 991".into(), file: "https://e.com/a.js?v=1".into(), line: 1, column: 1 }];
    let first = key(&load);
    load.errors[0].message = "Error 18: id 4".into();
    load.errors[0].file = "https://e.com/a.js?v=2".into();
    assert_eq!(first, key(&load));
}

#[test]
fn only_missing_or_broken_files_of_the_site_itself_count() {
    let site = "https://e.com/";
    for (url, kind, status, expected) in [
        ("app.js", "Script", 404, true),
        ("a.css", "Stylesheet", 500, true),
        ("f.woff2", "Font", 404, true),
        ("bg.png", "Image", 404, true),
        ("api/x", "Fetch", 500, true),
        ("api/x", "Fetch", 404, false),
        ("api/me", "XHR", 401, false),
        ("app.js", "Script", 403, false),
        ("app.js", "Script", 429, false),
        ("app.js", "Script", 503, false),
        ("app.js", "Script", 200, false),
        ("favicon.ico", "Image", 404, false),
        ("cdn-cgi/x.js", "Script", 404, false),
        ("https://other.example/a.js", "Script", 404, false),
    ] {
        let mut load = clean_load(Screen::Desktop);
        let url = Url::parse(site).unwrap().join(url).unwrap();
        load.requests = vec![request(url.as_str(), kind, status)];
        assert_eq!(judged(&load), if expected { vec!["NET-001"] } else { vec![] }, "{url} {kind} {status}");
        load.requests[0].ours = true;
        assert!(judged(&load).is_empty(), "what we stopped is not the site's fault");
    }
}

#[test]
fn mixed_content_is_high_when_the_browser_blocks_it() {
    let mut load = clean_load(Screen::Desktop);
    load.mixed = vec![Mixed { url: "http://e.com/a.js".into(), kind: "Script".into(), blocked: true }];
    let found = page(&load, &Site::new(&load.url), false);
    assert_eq!((found[0].check, found[0].severity), ("NET-003", Severity::High));
}

#[test]
fn a_picture_is_broken_when_the_server_says_so_too() {
    let src = "https://e.com/hero.jpg";
    for (status, mime, expected) in [
        (404, "text/html", true),
        (500, "text/html", true),
        (200, "text/html", true),
        (403, "text/html", false),
        (503, "text/html", false),
        (200, "image/svg+xml", false),
    ] {
        let mut load = clean_load(Screen::Desktop);
        load.page.pictures = vec![Picture { src: src.into(), broken: true, about: Some(element("img")), ..Picture::default() }];
        load.requests = vec![Request { mime: mime.into(), ..request(src, "Image", status) }];
        assert_eq!(judged(&load), if expected { vec!["PRES-001"] } else { vec![] }, "{status} {mime}");
    }
    let mut unexplained = clean_load(Screen::Desktop);
    unexplained.page.pictures = vec![Picture { src: src.into(), broken: true, about: Some(element("img")), ..Picture::default() }];
    assert!(judged(&unexplained).is_empty(), "no answer from the server, no claim");
}

#[test]
fn a_picture_without_alt_counts_unless_its_link_is_the_problem() {
    let mut load = clean_load(Screen::Desktop);
    load.page.pictures = vec![Picture { src: "https://e.com/a.jpg".into(), no_alt: true, about: Some(element("img")), ..Picture::default() }];
    assert_eq!(judged(&load), ["A11Y-001"]);
    load.page.pictures[0].about = Some(Element { in_control: true, ..element("img") });
    assert!(judged(&load).is_empty());
}

#[test]
fn nameless_controls_are_told_apart_and_hidden_ones_left_out() {
    for (role, tag, check) in [
        ("button", "button", "A11Y-003"),
        ("button", "div", "A11Y-003"),
        ("link", "a", "A11Y-011"),
        ("textbox", "input", "A11Y-002"),
        ("combobox", "select", "A11Y-002"),
    ] {
        let mut load = clean_load(Screen::Desktop);
        load.nameless = vec![Nameless { role: role.into(), about: element(tag) }];
        assert_eq!(judged(&load), [check]);
        for about in [
            Element { shown: false, ..element(tag) },
            Element { disabled: true, ..element(tag) },
            Element { hidden: true, ..element(tag) },
        ] {
            load.nameless[0].about = about;
            assert!(judged(&load).is_empty());
        }
    }
}

#[test]
fn a_page_is_too_wide_only_on_a_phone_and_only_with_something_that_sticks_out() {
    let mut load = clean_load(Screen::Phone);
    load.page.wide = Wide { screen: 390.0, page: 610.0, culprits: vec![element("table")] };
    assert_eq!(judged(&load), ["UX-010"]);
    load.page.wide.page = 398.0;
    assert!(judged(&load).is_empty(), "a few pixels are not worth a word");
    load.page.wide = Wide { screen: 390.0, page: 610.0, culprits: vec![] };
    assert!(judged(&load).is_empty());
    load.screen = Screen::Desktop;
    load.page.wide.culprits = vec![element("table")];
    assert!(judged(&load).is_empty());
}

#[test]
fn a_page_without_a_viewport_is_not_set_up_for_phones() {
    let mut load = clean_load(Screen::Phone);
    load.page.viewport = None;
    load.page.wide = Wide { screen: 980.0, page: 980.0, culprits: vec![] };
    assert_eq!(judged(&load), ["UX-011"]);
}

#[test]
fn small_targets_need_a_neighbour_that_is_too_close() {
    let rect = |x: f64, y: f64, w: f64, h: f64| Rect { x, y, w, h };
    let near = [rect(20.0, 0.0, 16.0, 16.0)];
    let far = [rect(60.0, 0.0, 16.0, 16.0)];
    let small = rect(0.0, 0.0, 16.0, 16.0);
    assert_eq!(crowded(&small, near.iter()), Some(4.0));
    assert_eq!(crowded(&small, far.iter()), None);
    assert_eq!(crowded(&rect(0.0, 0.0, 24.0, 24.0), near.iter()), None);

    let mut load = clean_load(Screen::Phone);
    let control = |rect, about| Control { rect, layer: 0, exempt: false, about };
    load.page.controls = vec![control(small, Some(element("a"))), control(near[0], None)];
    assert_eq!(judged(&load), ["A11Y-005"]);
    load.page.controls[1].layer = 1;
    assert!(judged(&load).is_empty(), "a cookie notice that floats over the page is not a neighbour");
    load.page.controls[1].layer = 0;
    load.page.controls[0].exempt = true;
    assert!(judged(&load).is_empty(), "a link inside a sentence is exempt");
}

#[test]
fn slow_means_poor_and_not_because_our_own_computer_was_busy() {
    let mut load = clean_load(Screen::Desktop);
    load.speed.lcp = 5200.0;
    assert_eq!(judged(&load), ["PERF-001"]);
    load.speed.busy = 3000.0;
    assert!(judged(&load).is_empty());
    load.speed = Speed { lcp: 3900.0, shift: 0.25, ..Speed::default() };
    assert!(judged(&load).is_empty());
    load.speed.shift = 0.4;
    assert_eq!(judged(&load), ["PERF-002"]);
}

#[test]
fn heavy_pictures_and_pages() {
    let picture = |n: u32, bytes| Request { bytes, ..request(&format!("https://e.com/{n}.jpg"), "Image", 200) };
    let mut load = clean_load(Screen::Desktop);
    load.requests = vec![picture(1, 999_999)];
    assert!(judged(&load).is_empty());
    load.requests = vec![picture(1, 2_400_000)];
    assert_eq!(judged(&load), ["PERF-004"]);
    load.requests = vec![picture(1, 6_000_000)];
    assert_eq!(judged(&load), ["PERF-004"], "the page is heavy because of that one picture");
    load.requests = (0..8).map(|n| picture(n, 700_000)).collect();
    assert_eq!(judged(&load), ["PERF-005"]);
    load.requests = vec![Request { bytes: 90_000_000, ..request("https://e.com/v.mp4", "Media", 200) }];
    assert!(judged(&load).is_empty());
}

#[test]
fn title_description_and_language() {
    let mut load = clean_load(Screen::Desktop);
    load.page.title = " \u{200b}".into();
    load.page.description = None;
    load.page.lang = String::new();
    assert_eq!(judged(&load), ["UX-001", "SEO-001", "A11Y-007"]);
    load.page.robots = "NOINDEX, follow".into();
    assert_eq!(judged(&load), ["UX-001", "A11Y-007"]);
}

#[test]
fn leftover_text_is_reported_with_its_element() {
    let mut load = clean_load(Screen::Desktop);
    load.page.suspects = vec![
        Suspect { text: "Hello undefined".into(), about: element("p") },
        Suspect { text: "undefined behaviour is a risk".into(), about: element("p") },
    ];
    let found = page(&load, &Site::new(&load.url), false);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].check, "PRES-002");
    assert!(found[0].element.is_some());
}

#[test]
fn certificates_that_should_have_been_renewed() {
    let c = |from: f64, to: f64| Certificate { from: from * DAY, to: to * DAY, ..Certificate::default() };
    let now = 1000.0 * DAY;
    assert!(expires_soon(&c(920.0, 1010.0), now), "90 days long, 10 left");
    assert!(!expires_soon(&c(930.0, 1020.0), now), "90 days long, 20 left");
    assert!(!expires_soon(&c(997.0, 1003.0), now), "six days long, three left, is how those work");
    assert!(expires_soon(&c(995.0, 1001.0), now));
    assert!(!expires_soon(&Certificate::default(), now), "not known");
}

#[test]
fn missing_safety_settings_are_named() {
    let mut load = clean_load(Screen::Desktop);
    load.headers = HashMap::from([("x-frame-options".to_string(), "DENY".to_string())]);
    assert_eq!(missing_headers(&load), ["Strict-Transport-Security", "Content-Security-Policy", "X-Content-Type-Options"]);
    load.url = Url::parse("https://shop.app/").unwrap();
    assert_eq!(missing_headers(&load), ["Content-Security-Policy", "X-Content-Type-Options"]);
    load.page.csp = true;
    load.headers.insert("x-content-type-options".into(), "NoSniff".into());
    assert!(missing_headers(&load).is_empty());
    // It is one setting for the whole site, so only the first page is judged.
    assert!(page(&clean_load(Screen::Desktop), &Site::new(&load.url), false).is_empty());
}

#[test]
fn an_address_without_encryption() {
    let mut load = clean_load(Screen::Desktop);
    load.url = Url::parse("http://e.com/").unwrap();
    load.certificate = None;
    assert_eq!(judged(&load), ["NET-007"]);
}

#[test]
fn a_key_in_the_source_is_critical() {
    let source = format!("line one\nconst k = 'sk_live_{}';", "4eC39HqLyjWDarjtT1zdp7dc");
    let hit = crate::text::find_keys(&source).remove(0);
    assert_eq!(hit.line, 2);
    let mut load = clean_load(Screen::Desktop);
    load.keys = vec![FoundKey { hit, file: "https://e.com/app.js".into() }];
    let found = page(&load, &Site::new(&load.url), false);
    assert_eq!((found[0].check, found[0].severity), ("SEC-001", Severity::Critical));
}

#[test]
fn walls_parked_names_and_empty_pages_are_not_the_site() {
    let with = |status, title: &str, text: &str| {
        let mut load = clean_load(Screen::Phone);
        load.status = status;
        load.page.title = title.into();
        load.page.text = text.into();
        unusable(&load)
    };
    let story = "We bake bread. ".repeat(30);
    assert_eq!(with(200, "Bakery", &story), None);
    for status in [401, 403, 429, 503] {
        assert_eq!(with(status, "Bakery", &story), Some(Unusable::Blocked));
    }
    assert_eq!(with(200, "Just a moment...", ""), Some(Unusable::Blocked));
    assert_eq!(with(200, "e.com", "Please verify you are human to continue"), Some(Unusable::Blocked));
    assert_eq!(with(404, "Bakery", &story), Some(Unusable::Unreachable));
    assert_eq!(with(500, "", "Internal error"), Some(Unusable::Unreachable));
    assert_eq!(with(200, "e.com", "This domain is for sale! Buy this domain today."), Some(Unusable::Empty));
    assert_eq!(with(200, "Welcome to nginx!", "Welcome to nginx! If you see this page"), Some(Unusable::Empty));
    assert_eq!(with(200, "", ""), Some(Unusable::Empty));
    let long = format!("{} The words buy this domain are in a long article. ", "Text about names. ".repeat(120));
    assert_eq!(with(200, "How names are sold", &long), None);
    let mut challenged = clean_load(Screen::Phone);
    challenged.headers.insert("cf-mitigated".into(), "challenge".into());
    assert_eq!(unusable(&challenged), Some(Unusable::Blocked));
}

#[test]
fn a_404_that_shows_the_right_page_is_not_broken() {
    let mut load = clean_load(Screen::Desktop);
    load.status = 404;
    assert!(!shows_an_error_page(&load));
    load.page.text = format!("Sorry, this page could not be found. {}", "Menu ".repeat(40));
    assert!(shows_an_error_page(&load));
    load.page.text = String::new();
    assert!(shows_an_error_page(&load));
}
