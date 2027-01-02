use super::*;

fn sid() -> SurfaceId {
    SurfaceId::new()
}

#[test]
fn task_surface_wins_when_several_drivers_are_open() {
    let (a, b) = (sid(), sid());
    assert_eq!(default_driver(&[a, b], Some(b)), Ok(b));
}

#[test]
fn single_open_driver_is_used_without_a_task_surface() {
    let a = sid();
    assert_eq!(default_driver(&[a], None), Ok(a));
}

#[test]
fn several_drivers_and_no_task_surface_asks_for_one() {
    let err = default_driver(&[sid(), sid()], None).unwrap_err();
    assert_eq!(err, "2 drivers open; pass surface id");
}

#[test]
fn a_surface_without_a_browser_names_the_tool_that_works() {
    assert!(default_driver(&[], Some(sid())).unwrap_err().contains("fetch_url"));
}

#[test]
fn task_surface_that_is_not_open_falls_back_to_the_only_driver() {
    let (a, closed) = (sid(), sid());
    assert_eq!(default_driver(&[a], Some(closed)), Ok(a));
    assert!(default_driver(&[a, sid()], Some(closed)).is_err());
}

#[test]
fn task_surface_reads_the_payload() {
    let s = sid();
    assert_eq!(task_surface(&json!({ "surface_id": s.to_string() })), Some(s));
    assert_eq!(task_surface(&json!({ "surface_id": "nope" })), None);
    assert_eq!(task_surface(&json!({})), None);
}

#[test]
fn synthesize_dom_artefact_emits_structured_html_and_headings() {
    use t3rnel_power_testing_gateway::{Element, Snapshot};
    let snap = Snapshot {
        url: "https://example.test/provider".into(),
        title: "Provider Dashboard".into(),
        text_digest: "Welcome back Privacy Terms".into(),
        elements: vec![
            Element {
                reference: "e1".into(),
                kind: "button".into(),
                role: Some("button".into()),
                name: "Save".into(),
                value: None,
                placeholder: None,
                input_type: None,
                href: None,
                selector: None,
                state: None,
                bounds: None,
                enabled: true,
                visible: true,
            },
            Element {
                reference: "e2".into(),
                kind: "input".into(),
                role: Some("textbox".into()),
                name: "Email".into(),
                value: None,
                placeholder: Some("you@example.com".into()),
                input_type: None,
                href: None,
                selector: None,
                state: None,
                bounds: None,
                enabled: true,
                visible: true,
            },
        ],
        a11y_tree: Some("main navigation".into()),
        console_errors: vec![],
        failed_requests: vec![],
        build: None,
        head: Some(t3rnel_power_testing_gateway::PageHead {
            lang: "en".into(),
            description: Some("Jobs near you".into()),
            og_title: None,
            og_description: None,
            canonical: None,
        }),
    };
    let (headings, landmarks) = extract_headings_and_landmarks(&snap);
    assert_eq!(headings, vec!["Provider Dashboard"]);
    assert!(landmarks.contains(&"main".to_string()));

    let dom = synthesize_dom_artefact(&snap);
    assert!(dom.contains("<html lang=\"en\">"));
    assert!(dom.contains("<meta name=\"description\" content=\"Jobs near you\">"), "{dom}");
    assert!(!dom.contains("og:title"), "nothing the page did not declare: {dom}");
    assert!(dom.contains("<title>Provider Dashboard</title>"));
    assert!(dom.contains("<main role=\"main\">"));
    assert!(dom.contains("<button aria-label=\"Save\">Save</button>"));
    assert!(dom.contains("aria-label=\"Email\""));
    // A type the driver did not report is left out, not guessed: "text" made every password look unmasked.
    assert!(!dom.contains("type="), "{dom}");
    let mut masked = snap.clone();
    masked.elements[1].input_type = Some("password".into());
    let dom = synthesize_dom_artefact(&masked);
    assert!(dom.contains("<input type=\"password\" aria-label=\"Email\""), "{dom}");

    // With a real heading on the page, the title is not passed off as one.
    let mut snap = snap;
    snap.elements.push(Element { kind: "h2".into(), role: Some("heading".into()), name: "Jobs".into(), ..snap.elements[0].clone() });
    let dom = synthesize_dom_artefact(&snap);
    assert!(dom.contains("<h2>Jobs</h2>"));
    assert!(!dom.contains("<h1>Provider Dashboard</h1>"), "{dom}");
}

// A canvas app's words arrive as text and status elements; dropping them hid a privacy link from the checks.
#[test]
fn synthesize_dom_artefact_keeps_plain_text_and_messages() {
    use t3rnel_power_testing_gateway::{Element, Snapshot};
    let element = |role: &str, name: &str| Element {
        reference: "h0".into(),
        kind: "text".into(),
        role: Some(role.into()),
        name: name.into(),
        value: None,
        placeholder: None,
        input_type: None,
        href: None,
        selector: None,
        state: None,
        bounds: None,
        enabled: true,
        visible: true,
    };
    let snap = Snapshot {
        url: "https://example.test/".into(),
        title: "App".into(),
        text_digest: String::new(),
        elements: vec![element("text", "Read our Privacy Policy"), element("status", "Saved <ok>")],
        a11y_tree: None,
        console_errors: vec![],
        failed_requests: vec![],
        build: None,
        head: None,
    };
    let dom = synthesize_dom_artefact(&snap);
    assert!(dom.contains("<p>Read our Privacy Policy</p>"), "{dom}");
    assert!(dom.contains("<html data-head=\"unseen\">"), "{dom}");

    // A link the driver gave no address for is not written as an empty one.
    let mut linked = snap;
    linked.elements = vec![element("link", "Pricing"), element("status", "Saved <ok>")];
    let dom = synthesize_dom_artefact(&linked);
    assert!(dom.contains("<a>Pricing</a>"), "{dom}");
    assert!(dom.contains("<p role=\"status\">Saved &lt;ok&gt;</p>"), "{dom}");
}

#[test]
fn vault_entry_is_never_taken_as_the_target_url() {
    assert_eq!(explicit_target(&json!({"entry": "persona.customer"})), None);
    assert_eq!(
        explicit_target(&json!({"entry": "persona.customer", "url": "https://t.example/login"})).as_deref(),
        Some("https://t.example/login")
    );
    assert_eq!(explicit_target(&json!({"target": "https://t.example/"})).as_deref(), Some("https://t.example/"));
}
