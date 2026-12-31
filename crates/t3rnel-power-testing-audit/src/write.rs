//! Turns what was measured into what a business owner and a developer can both use.

use crate::facts::{Element, PaleText, Screen};
use crate::judge::{contrast, find_check, Detail, Sighting};
use crate::loadlog::{Certificate, Request, ScriptError};
use crate::model::{Problem, Severity};
use crate::text::{cap, clean, plural, quoted, seconds, shorten_html, size, with_attribute};
use url::Url;

const HTML: usize = 300;

#[derive(Default)]
struct Draft {
    title: String,
    description: String,
    impact: String,
    /// What was measured, one fact a line.
    evidence: Vec<String>,
    steps: Vec<String>,
    fix: String,
    fix_code: Option<String>,
}

/// These are true of a page as a whole, so what is counted is pages.
const OF_A_PAGE: &[&str] = &[
    "UX-001", "UX-010", "UX-011", "SEO-001", "SEO-004", "SEO-005", "A11Y-007", "PERF-001", "PERF-002", "PERF-005", "NET-005", "NET-006",
    "NET-007", "PRES-004", "PRES-005",
];

/// `sightings` is never empty; the first is the example.
pub fn problem(check: &'static str, severity: Severity, sightings: &[Sighting]) -> Problem {
    let first = &sightings[0];
    let mut pages: Vec<String> = Vec::new();
    let mut things: Vec<&str> = Vec::new();
    for s in sightings {
        let page = s.page.to_string();
        if !pages.contains(&page) {
            pages.push(page);
        }
        if !things.contains(&s.key.as_str()) {
            things.push(&s.key);
        }
    }
    let count = if OF_A_PAGE.contains(&check) { pages.len() } else { things.len() };
    let mut draft = draft(first, count);
    let mut evidence = vec![format!("Page: {}", first.page)];
    // What only a phone shows cannot be found on a computer without its phone view.
    if first.screen == Screen::Phone && first.element.is_some() {
        evidence.push("Seen at the width of a phone, 390 px".into());
        if !draft.steps.iter().any(|s| s == PHONE_VIEW) {
            draft.steps.insert(1, PHONE_VIEW.into());
        }
    }
    if let (Some(e), false) = (&first.element, matches!(first.detail, Detail::Key(_))) {
        evidence.push(format!("Element: {}", shorten_html(&e.html, HTML)));
    }
    evidence.append(&mut draft.evidence);
    let mut told = vec![first.key.as_str()];
    let mut more = Vec::new();
    for s in sightings.iter().skip(1) {
        if !told.contains(&s.key.as_str()) && more.len() < 4 {
            told.push(&s.key);
            if let Some(line) = in_short(s) {
                more.push(format!("Also: {line}"));
            }
        }
    }
    evidence.append(&mut more);
    if pages.len() > 1 {
        evidence.push(format!("Seen on {} of the pages checked.", pages.len()));
    }
    Problem {
        check_id: check.to_string(),
        kind: find_check(check).kind,
        severity,
        title: draft.title,
        page_url: first.page.to_string(),
        description: draft.description,
        impact: draft.impact,
        evidence: evidence.join("\n"),
        steps: draft.steps,
        fix: draft.fix,
        fix_code: draft.fix_code,
        count,
        pages,
        sensitive: check == "SEC-001",
    }
}

fn draft(s: &Sighting, n: usize) -> Draft {
    let page = &s.page;
    let e = s.element.clone().unwrap_or_default();
    match &s.detail {
        Detail::Button => button(page, &e, n),
        Detail::LinkName => link_name(page, &e, n),
        Detail::Field => field(page, &e, n),
        Detail::Alt(p) => alt(page, &e, &p.src, n),
        Detail::Pale(p) => pale(page, p, n),
        Detail::Wide { screen, page: width } => wide(page, &e, *screen, *width),
        Detail::NoPhoneLayout { width } => no_phone_layout(page, *width),
        Detail::Small { rect, gap } => small(page, &e, rect.w, rect.h, *gap, n),
        Detail::Picture { picture, status } => broken_picture(page, &e, &picture.src, *status, n),
        Detail::Leftover { what, text } => leftover(page, &e, what, text, n),
        Detail::Link { url, status, text, in_menu } => broken_link(page, url, *status, text, *in_menu, n),
        Detail::Failed(r) => failed_file(page, r, n),
        Detail::Script { error, own } => script(page, error, *own, n),
        Detail::Mixed(m) => mixed(page, &m.url, &m.kind, m.blocked, n),
        Detail::Headers { missing } => headers(page, missing),
        Detail::Certificate { certificate, now } => certificate_ends(page, certificate, *now),
        Detail::BadCertificate { error, certificate, now } => bad_certificate(page, error, certificate.as_ref(), *now),
        Detail::NotEncrypted => not_encrypted(page),
        Detail::PasswordSentOpen => password_open(page, &e),
        Detail::PasswordInAddress => password_in_address(page, &e),
        Detail::NoPrivacyPolicy { asks } => no_privacy(page, asks),
        Detail::ThinPrivacyPage { characters } => thin_privacy(page, *characters),
        Detail::Key(k) => key(k.hit.name, &k.hit.masked, &k.file, k.hit.line, n),
        Detail::Slow { speed, file } => slow(page, speed, file.as_ref(), &e, s.screen),
        Detail::Jumps { speed } => jumps(page, speed.shift, &e, s.screen),
        Detail::HeavyPicture { bytes, url, picture } => {
            let sizes = picture.as_ref().map(|p| (p.natural_width, p.natural_height, e.rect.w, e.rect.h));
            heavy_picture(page, *bytes, url, sizes, &e, n)
        }
        Detail::HeavyPage { bytes, parts } => heavy_page(page, *bytes, parts),
        Detail::NoTitle { h1 } => no_title(page, h1, n),
        Detail::NoDescription => no_description(page, n),
        Detail::SameTitle(title) => same(page, "title", title, n),
        Detail::SameDescription(text) => same(page, "description", text, n),
        Detail::NoLanguage { html_tag } => no_language(page, html_tag),
    }
}

/// One line about another example of the same problem.
fn in_short(s: &Sighting) -> Option<String> {
    let html = || s.element.as_ref().map(|e| shorten_html(&e.html, 140)).unwrap_or_default();
    Some(match &s.detail {
        Detail::Button | Detail::LinkName | Detail::Field => html(),
        Detail::Alt(p) => file_name(&p.src),
        Detail::Pale(p) => format!("{} at {:.1} to 1", quoted(&p.about.text, 50), p.ratio),
        Detail::Small { rect, .. } => format!("{:.0} by {:.0} pixels: {}", rect.w, rect.h, html()),
        Detail::Picture { picture, status } => format!("{} ({})", cap(&picture.src, 200), answer(*status)),
        Detail::Leftover { text, .. } => format!("{} on {}", quoted(text, 80), s.page),
        Detail::Link { url, status, text, .. } => format!("{} leads to {} ({status})", link_words(text), cap(url.as_str(), 200)),
        Detail::Failed(r) => format!("{} ({})", cap(&r.asked, 200), answer(r.status)),
        Detail::Script { error, .. } => format!("{} at {} line {}", quoted(&error.message, 120), file_name(&error.file), error.line),
        Detail::Mixed(m) => cap(&m.url, 200),
        Detail::Key(k) => format!("{} in {} line {}", k.hit.masked, k.file, k.hit.line),
        Detail::HeavyPicture { bytes, url, .. } => format!("{} at {}", file_name(url), size(*bytes)),
        _ => return None,
    })
}

// ---- small pieces of sentences ----

/// The last part of an address, the way people name a file.
fn file_name(url: &str) -> String {
    if url.starts_with("data:") {
        return "a picture inside the page's code".into();
    }
    let path = url.split(['?', '#']).next().unwrap_or(url).trim_end_matches('/');
    let last = path.rsplit('/').next().unwrap_or(path);
    cap(&clean(&urlencoding_free(last)), 60)
}

/// `%20` and its like, undone where that gives readable text.
fn urlencoding_free(s: &str) -> String {
    let pairs = format!("x={}", s.replace('+', "%2B").replace('&', "%26"));
    let decoded = url::form_urlencoded::parse(pairs.as_bytes()).next().map(|(_, v)| v.into_owned());
    decoded.filter(|d| !d.contains('\u{fffd}')).unwrap_or_else(|| s.to_string())
}

fn path_of(url: &Url) -> String {
    cap(&clean(&urlencoding_free(url.path())), 80)
}

fn in_place(e: &Element) -> String {
    match e.place.as_str() {
        "" => String::new(),
        place => format!(" in the {place}"),
    }
}

fn answer(status: u16) -> String {
    match status {
        404 => "404, not found".into(),
        410 => "410, removed".into(),
        200 => "a web page instead of a picture".into(),
        s => format!("{s}, server error"),
    }
}

fn link_words(text: &str) -> String {
    if clean(text).is_empty() {
        "a link without text".into()
    } else {
        format!("the link {}", quoted(text, 50))
    }
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

fn before_after(before: &str, after: &str) -> Option<String> {
    Some(format!("<!-- Before -->\n{before}\n\n<!-- After -->\n{after}"))
}

/// An attribute value that is safe inside quotes.
fn attribute(s: &str) -> String {
    cap(&clean(s), 80).replace('"', "'").replace(['<', '>'], "")
}

fn open_page(page: &Url) -> String {
    format!("Open {} in Chrome.", cap(page.as_str(), 220))
}

const PHONE_VIEW: &str = "Press F12, then the phone-and-tablet button at the top left of the panel, and choose a phone or a width of 390.";

fn look_up_name(thing: &str) -> Vec<String> {
    vec![
        format!("Right-click {thing} and choose Inspect."),
        "In the panel that opens, choose the Accessibility tab, next to Styles.".into(),
        "Look at Name under Computed Properties: it is empty.".into(),
    ]
}

fn steps(page: &Url, rest: impl IntoIterator<Item = String>) -> Vec<String> {
    std::iter::once(open_page(page)).chain(rest).collect()
}

fn id_of(open: &str) -> Option<String> {
    let at = open.find(" id=\"")? + 5;
    let id = open[at..].split('"').next()?;
    (!id.is_empty() && !id.contains('…')).then(|| id.to_string())
}

// ---- accessibility ----

fn button(page: &Url, e: &Element, n: usize) -> Draft {
    let place = in_place(e);
    let which = if e.clue.is_empty() { "button".to_string() } else { format!("{} button", quoted(&e.clue, 40)) };
    let title = match (n, e.clue.is_empty()) {
        (1, true) => format!("A button{place} has no name a screen reader can read"),
        (1, false) => format!("The {which}{place} has no name a screen reader can read"),
        (_, true) => format!("{n} buttons have no name a screen reader can read"),
        (_, false) => format!("{n} buttons have no name a screen reader can read, for example the {which}{place}"),
    };
    let open = shorten_html(&e.open, HTML);
    let name = if e.clue.is_empty() { "Say here what the button does".to_string() } else { attribute(&capital(&e.clue)) };
    Draft {
        title,
        description: "The button has no text, and nothing in its code says what it does. People see an icon; assistive software has only the word “button” to read out.".into(),
        impact: "People who use a screen reader, and people who control their computer by voice, cannot tell what this button is for. If it is a step they need, such as opening the menu or the cart, they are stuck there.".into(),
        evidence: vec!["Name computed by Chrome: (empty)".into()],
        steps: steps(page, look_up_name("the button")),
        fix: "Give the button a short name that says what it does. If only the icon should be visible, put the name in aria-label.".into(),
        fix_code: before_after(&format!("{open}…</{}>", e.tag), &format!("{}…</{}>", with_attribute(&open, &format!("aria-label=\"{name}\"")), e.tag)),
    }
}

fn link_name(page: &Url, e: &Element, n: usize) -> Draft {
    let place = in_place(e);
    let to = Url::parse(&e.href).ok();
    let target = match &to {
        Some(u) if u.host_str() == page.host_str() => path_of(u),
        Some(u) => u.host_str().unwrap_or("").to_string(),
        None => String::new(),
    };
    let which = if target.is_empty() { "link".into() } else { format!("link to {target}") };
    let title = if n == 1 {
        format!("The {which}{place} has no name a screen reader can read")
    } else {
        format!("{n} links have no name a screen reader can read, for example the {which}{place}")
    };
    let open = shorten_html(&e.open, HTML);
    let name = match (&to, e.clue.is_empty()) {
        (_, false) => attribute(&capital(&e.clue)),
        (Some(u), true) if u.path() == "/" && u.host_str() == page.host_str() => "Home".to_string(),
        _ => "Say here where the link goes".to_string(),
    };
    Draft {
        title,
        description: "The link has no text, no description of the picture inside it and no label. People see an icon or a picture; assistive software can only read out “link”, or spell out the address.".into(),
        impact: "People who use a screen reader cannot tell where the link goes, so they skip it or have to open it to find out. Search engines also use the words of a link to understand the page behind it.".into(),
        evidence: vec!["Name computed by Chrome: (empty)".into(), format!("Leads to: {}", cap(&e.href, 200))],
        steps: steps(page, look_up_name("the link")),
        fix: "Say in the link where it goes: with visible text, with alt text on the picture inside it, or with aria-label.".into(),
        fix_code: before_after(&format!("{open}…</a>"), &format!("{}…</a>", with_attribute(&open, &format!("aria-label=\"{name}\"")))),
    }
}

fn field(page: &Url, e: &Element, n: usize) -> Draft {
    let place = in_place(e);
    let known = if e.field.is_empty() { &e.clue } else { &e.field };
    let kind = match (e.tag.as_str(), e.kind.as_str()) {
        ("select", _) => "drop-down list",
        ("textarea", _) => "text box",
        (_, "checkbox") => "tick box",
        (_, "radio") => "option button",
        (_, "email") => "email field",
        (_, "tel") => "phone number field",
        (_, "search") => "search field",
        (_, "password") => "password field",
        _ => "field",
    };
    let which = if known.is_empty() { format!("A {kind}").replace("A email", "An email").replace("A option", "An option") } else { format!("The {} {kind}", quoted(known, 40)) };
    let title = if n == 1 {
        format!("{which}{place} has no label")
    } else {
        let example = if known.is_empty() { format!("a {kind}{place}").replace("a email", "an email").replace("a option", "an option") } else { format!("{}{place}", quoted(known, 40)) };
        format!("{n} form fields have no label, for example {example}")
    };
    let open = shorten_html(&e.open, HTML);
    let id = id_of(&e.open);
    let (for_id, input) = match &id {
        Some(id) => (id.clone(), open.clone()),
        None => ("your-field".to_string(), with_attribute(&open, "id=\"your-field\"")),
    };
    let words = match known.as_str() {
        "" => "What to fill in here".to_string(),
        k => attribute(&capital(&k.replace(['_', '-', '[', ']'], " "))).trim().to_string(),
    };
    Draft {
        title,
        description: "Nothing in the page's code says what belongs in this field: it has no label, no placeholder text and no aria-label. Text that merely stands near it is not connected to it.".into(),
        impact: "People who use a screen reader hear only that there is a field, and have to guess what to fill in. For everybody else, a click on the words next to the field does not put the cursor in it.".into(),
        evidence: vec!["Name computed by Chrome: (empty)".into()],
        steps: steps(page, look_up_name("the field")),
        fix: "Connect a label to the field: the label's “for” must be the same as the field's “id”.".into(),
        fix_code: before_after(&open, &format!("<label for=\"{for_id}\">{words}</label>\n{input}")),
    }
}

fn alt(page: &Url, e: &Element, src: &str, n: usize) -> Draft {
    let name = file_name(src);
    let title = if n == 1 { format!("The picture {name} has no text description") } else { format!("{n} pictures have no text description, for example {name}") };
    let open = shorten_html(&e.open, HTML);
    Draft {
        title,
        description: "The picture has no alt attribute, the text that stands in for a picture where it cannot be seen.".into(),
        impact: "People who use a screen reader hear the file name, or nothing, where others see the picture. The same text is shown when a picture does not load, and it is what image search has to go on.".into(),
        evidence: vec![format!("Picture: {}", cap(src, 300)), "alt attribute: (missing)".into()],
        steps: steps(page, [
            "Right-click the picture and choose Inspect.".to_string(),
            "Look at the highlighted line of code: there is no alt=\"…\" in it.".into(),
        ]),
        fix: "Add an alt text that says in a few words what the picture shows. If it is only decoration, use alt=\"\" so that screen readers skip it.".into(),
        fix_code: before_after(&open, &with_attribute(&open, "alt=\"Say here what the picture shows\"")),
    }
}

fn pale(page: &Url, p: &PaleText, n: usize) -> Draft {
    let words = quoted(&p.about.text, 45);
    let title = if n == 1 {
        format!("The text {words} is hard to read: its contrast is {:.1} to 1, the minimum is {} to 1", p.ratio, p.needed)
    } else {
        format!("Text in {n} places is hard to read, for example {words} with a contrast of {:.1} to 1", p.ratio)
    };
    let better = contrast::repaired(p.ink, p.ground, p.needed);
    let (ink, ground) = (contrast::hex(p.ink), contrast::hex(p.ground));
    let kind = if p.needed < 4.0 { "large text" } else { "text of this size" };
    Draft {
        title,
        description: format!("The text is {ink} on a background of {ground}. That is a contrast of {:.2} to 1. The accessibility standard WCAG 2 (level AA) asks for at least {} to 1 for {kind}.", p.ratio, p.needed),
        impact: "People with weak eyesight, older people, and anybody with a phone in bright sunlight have trouble reading it, or miss it.".into(),
        evidence: vec![
            format!("Text: {}", quoted(&p.about.text, 120)),
            format!("Text colour {ink}, background {ground}, contrast {:.2} to 1, needed {} to 1", p.ratio, p.needed),
            format!("Text size: {:.0} px{}", p.px, if p.bold { ", bold" } else { "" }),
        ],
        steps: steps(page, [
            format!("Find the text {words}, right-click it and choose Inspect."),
            "In the Styles panel, click the small coloured square next to “color”.".into(),
            "Read “Contrast ratio” in the colour picker.".into(),
        ]),
        fix: format!("Use a text colour that stands out more. {} on the same background gives {:.1} to 1.", contrast::hex(better), contrast::ratio_of(better, p.ground)),
        fix_code: Some(format!("/* Before */\ncolor: {ink};\n\n/* After */\ncolor: {};", contrast::hex(better))),
    }
}

fn no_language(page: &Url, html_tag: &str) -> Draft {
    let tag = shorten_html(html_tag, HTML);
    Draft {
        title: "The page does not say which language it is written in".into(),
        description: "The html tag has no lang attribute.".into(),
        impact: "A screen reader picks the voice for the language of its user, so a page in another language can be read out with the wrong pronunciation. Browsers use the same setting to offer a translation.".into(),
        evidence: vec![format!("First tag of the page: {tag}")],
        steps: steps(page, ["Right-click an empty part of the page and choose View page source.".to_string(), "Look at the <html> tag near the top: it has no lang.".into()]),
        fix: "Add the code of the page's language to the html tag: en for English, fr for French, sn for Shona, and so on.".into(),
        fix_code: before_after(&tag, &with_attribute(&tag, "lang=\"en\"")),
    }
}

// ---- accounts and privacy ----

fn password_open(page: &Url, e: &Element) -> Draft {
    let open = shorten_html(&e.open, HTML);
    Draft {
        title: "A password is sent without encryption".into(),
        description: "The password box is on a page, or in a form, that uses http instead of https.".into(),
        impact: "Anyone on the same network as a visitor, on public wifi for example, can read the password as it travels.".into(),
        evidence: vec![format!("The password box: {open}")],
        steps: steps(page, ["Right-click the password box and choose Inspect.".to_string(), "Look at the address of the page and the action of the form: one of them starts with http://.".into()]),
        fix: "Serve the page over https and send the form to an https address. Redirect every http request to https.".into(),
        fix_code: None,
    }
}

fn password_in_address(page: &Url, e: &Element) -> Draft {
    let open = shorten_html(&e.open, HTML);
    Draft {
        title: "A password would end up in the web address".into(),
        description: "The sign-in form is sent with method=\"get\", which puts what was typed into the address.".into(),
        impact: "Addresses are kept in the browser's history and in server logs, so the password can be read there later.".into(),
        evidence: vec![format!("The password box: {open}")],
        steps: steps(page, ["Right-click the password box and choose Inspect.".to_string(), "Look at the <form> around it: its method is get.".into()]),
        fix: "Send the form with method=\"post\".".into(),
        fix_code: Some("<!-- Before -->\n<form method=\"get\" action=\"…\">\n\n<!-- After -->\n<form method=\"post\" action=\"…\">".into()),
    }
}

fn no_privacy(page: &Url, asks: &str) -> Draft {
    let what = if asks == "password" { "a password" } else { "an email address" };
    Draft {
        title: "The page asks for personal details and links no privacy policy".into(),
        description: format!("There is a box for {what}, and nothing on the page mentions privacy."),
        impact: "Visitors cannot see what happens to their details. Data protection laws in many countries require that they can, at the moment they are asked.".into(),
        evidence: vec![format!("The page asks for {what}. No link and no text on it mentions privacy.")],
        steps: steps(page, ["Find the box that asks for your details.".to_string(), "Look for a privacy link near it and at the bottom of the page: there is none.".into()]),
        fix: "Write a privacy page that says what you collect, why, how long you keep it and who to ask, and link it next to the form and in the footer.".into(),
        fix_code: None,
    }
}

fn thin_privacy(page: &Url, characters: usize) -> Draft {
    Draft {
        title: "The privacy page says almost nothing".into(),
        description: format!("The whole page holds {characters} characters of text."),
        impact: "A privacy page has to say what is collected, why, how long it is kept, who it is shared with and who to ask. This one is too short to do that.".into(),
        evidence: vec![format!("Text on the page: {characters} characters")],
        steps: steps(page, ["Read the page from top to bottom.".to_string(), "Check whether it says what is collected and how to have it removed.".into()]),
        fix: "Write out what you collect, why, how long you keep it, who receives it, and how a person can ask to see or delete it.".into(),
        fix_code: None,
    }
}

// ---- layout ----

fn wide(page: &Url, e: &Element, screen: f64, width: f64) -> Draft {
    let out = (e.rect.x + e.rect.w - screen).max(0.0);
    let open = shorten_html(&e.open, HTML);
    let (fix, code) = match e.tag.as_str() {
        "img" | "video" | "iframe" | "svg" | "canvas" => (
            "Let the element shrink with the screen.".to_string(),
            format!("{} {{\n  max-width: 100%;\n  height: auto;\n}}", e.tag),
        ),
        "table" | "pre" => (
            "Let the wide part scroll on its own inside the page, so that the rest stays in place.".to_string(),
            format!("<div style=\"overflow-x: auto\">\n  {open}…</{}>\n</div>", e.tag),
        ),
        _ => (
            "Find what gives this element its width: a fixed width, a min-width, a negative margin or a word that cannot break. Limit it to the width of the screen.".to_string(),
            format!("/* for {} */\nmax-width: 100%;\nmin-width: 0;\noverflow-wrap: anywhere;", cap(&open, 200)),
        ),
    };
    Draft {
        title: format!("On a phone the page is {:.0} pixels too wide, so visitors have to scroll sideways", width - screen),
        description: format!("On a phone screen {screen:.0} pixels wide the page takes up {width:.0}. The element below sticks out {out:.0} pixels to the right."),
        impact: "Visitors on a phone see a page that slides from side to side, with text or buttons partly off the screen.".into(),
        evidence: vec![
            format!("Screen width: {screen:.0} px, page width: {width:.0} px"),
            format!("The element runs from {:.0} px to {:.0} px", e.rect.x, e.rect.x + e.rect.w),
        ],
        steps: steps(page, [PHONE_VIEW.to_string(), "Reload the page and drag it to the left: it moves, and there is empty space or cut-off content on the right.".into()]),
        fix,
        fix_code: Some(code),
    }
}

fn no_phone_layout(page: &Url, width: f64) -> Draft {
    Draft {
        title: "The page is not set up for phones: it opens as a tiny copy of the desktop page".into(),
        description: format!("The page has no viewport setting, so a phone lays it out {width:.0} pixels wide and then shrinks it to fit the screen."),
        impact: "Visitors on a phone get text and buttons that are too small to read or tap until they zoom in, and then have to scroll sideways.".into(),
        evidence: vec!["<meta name=\"viewport\">: (missing, or without a width)".into(), format!("Width used by a phone with a 390 px screen: {width:.0} px")],
        steps: steps(page, [PHONE_VIEW.to_string(), "Reload the page: everything is there, but very small.".into()]),
        fix: "Add the viewport setting inside <head>. Then look at the pages at a width of 390 pixels, because parts with a fixed width may need changes too.".into(),
        fix_code: Some("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">".into()),
    }
}

fn small(page: &Url, e: &Element, w: f64, h: f64, gap: f64, n: usize) -> Draft {
    let what = if e.tag == "a" { "link" } else if e.tag == "button" || e.kind == "button" || e.kind == "submit" { "button" } else { "control" };
    let known = if e.text.is_empty() { &e.clue } else { &e.text };
    let which = if known.is_empty() { format!("a {what}{}", in_place(e)) } else { format!("the {} {what}{}", quoted(known, 30), in_place(e)) };
    let title = if n == 1 {
        format!("{} is too small to tap safely on a phone: {w:.0} by {h:.0} pixels", capital(&which))
    } else {
        format!("{n} links or buttons are too small to tap safely on a phone, for example {which}")
    };
    let room = if gap < 1.0 { "it touches the next one".to_string() } else { format!("the next one is {gap:.0} pixels away") };
    Draft {
        title,
        description: format!("On a phone this {what} is {w:.0} by {h:.0} pixels, and {room}. The accessibility standard WCAG 2.2 (level AA) asks for 24 by 24 pixels, or enough free space around it."),
        impact: "People tap the wrong thing or need several tries. It is hardest for people with large fingers or unsteady hands.".into(),
        evidence: vec![format!("Size: {w:.0} by {h:.0} px on a 390 px wide screen; free space to the nearest other one: {gap:.0} px")],
        steps: steps(page, [PHONE_VIEW.to_string(), format!("Right-click {which} and choose Inspect: its size is shown next to it on the page.")]),
        fix: "Make the area that can be tapped larger with padding. The text or icon itself can stay the same size.".into(),
        fix_code: Some(format!("/* for {} */\ndisplay: inline-block;\nmin-width: 24px;\nmin-height: 24px;\npadding: 8px;", shorten_html(&e.open, 160))),
    }
}

// ---- content and links ----

fn broken_picture(page: &Url, e: &Element, src: &str, status: u16, n: usize) -> Draft {
    let name = file_name(src);
    let title = if n == 1 { format!("The picture {name} does not load") } else { format!("{n} pictures do not load, for example {name}") };
    let open = shorten_html(&e.open, HTML);
    let fix = if status >= 500 {
        "The server fails while it prepares this picture. Look in the server's error log at the time of the request, or serve the picture as a plain file."
    } else {
        "Put the file back at this address, or correct the address in the page. Check capital letters and the folder: most servers treat Hero.jpg and hero.jpg as two different files."
    };
    Draft {
        title,
        description: format!("The page asks for this picture and the server answers with {}. Visitors see an empty space or the symbol for a broken picture.", answer(status)),
        impact: "Visitors miss what the picture was meant to show, and the page looks neglected. On a shop or menu page they cannot see what they would be buying.".into(),
        evidence: vec![format!("Picture: {}", cap(src, 400)), format!("Answer of the server: {} (the same in two visits)", answer(status))],
        steps: vec![open_page(page), "Look at the outlined place on the page.".into(), format!("Or open the picture itself: {}", cap(src, 240))],
        fix: fix.into(),
        fix_code: Some(open),
    }
}

fn leftover(page: &Url, e: &Element, what: &str, text: &str, n: usize) -> Draft {
    let shown = quoted(text, 60);
    let more = if n > 1 { format!(" in {n} places") } else { String::new() };
    let (description, impact, fix, code) = match what {
        "Lorem ipsum" => (
            "The page still has the filler text that designers use before the real text is written.",
            "Visitors see text that means nothing, on a page that is supposed to tell them about your business.",
            "Replace the filler with your own text, or remove this part of the page until the text is ready.",
            None,
        ),
        "a template placeholder" => (
            "The page shows the name of a value, in the notation programmers use, where the value itself should be.",
            "Visitors see computer code in the middle of a sentence and miss the information that belongs there.",
            "The template was not filled in. Check that the name in the placeholder is spelled the way the data has it, and that this part of the page goes through the template engine.",
            None,
        ),
        "[object Object]" => (
            "The page shows “[object Object]”. A script put a whole record on the page instead of one of its fields.",
            "Visitors see computer code and miss the information that belongs there.",
            "Show one field of the record instead of the record itself.",
            Some("// Before\nelement.textContent = item;\n\n// After: use the field you want to show\nelement.textContent = item.name;".to_string()),
        ),
        _ => (
            "The page shows a value that a script did not have. The word is what JavaScript writes when something is missing.",
            "Visitors see a mistake where a name, a price or a number should be, and miss the information that belongs there.",
            "Find out why the value is missing at this point, and decide what to show when it is.",
            Some("// Before\nelement.textContent = value;\n\n// After: leave it empty, or show something that makes sense\nelement.textContent = value ?? \"\";".to_string()),
        ),
    };
    Draft {
        title: format!("Visitors see leftover code or filler text on the page: {shown}{more}"),
        description: description.into(),
        impact: impact.into(),
        evidence: vec![format!("Text on the page: {}", quoted(text, 200))],
        steps: steps(page, [format!("Press Ctrl+F and search for {}.", quoted(text, 40)), format!("It is in this element: {}", shorten_html(&e.open, 180))]),
        fix: fix.into(),
        fix_code: code,
    }
}

fn broken_link(page: &Url, url: &Url, status: u16, text: &str, in_menu: bool, n: usize) -> Draft {
    let words = link_words(text);
    let to = match status {
        404 | 410 => format!("a page that does not exist ({status})"),
        _ => format!("a page that only shows an error ({status})"),
    };
    let title = if n == 1 { format!("{} leads to {to}", capital(&words)) } else { format!("{n} links lead to an error, for example {words} ({status})") };
    let place = if in_menu { "It is in the menu, header or footer, where most visitors look first. " } else { "" };
    let link = quoted(text, 60);
    let before = format!("<a href=\"{}\">{}</a>", attribute_url(url), clean(text));
    Draft {
        title,
        description: format!("{} on this page points to {}, and the server answers {}. We asked twice and then opened it in a browser, which showed an error page.", capital(&words), cap(url.as_str(), 300), answer(status)),
        impact: format!("{place}Visitors who follow the link come to a dead end and may leave. Search engines meet the same dead end."),
        evidence: vec![format!("Link: {link} to {}", cap(url.as_str(), 400)), format!("Answer of the server: {}", answer(status))],
        steps: vec![open_page(page), format!("Click {words}."), format!("Or open {} directly.", cap(url.as_str(), 240))],
        fix: if status >= 500 {
            "The server fails while it makes this page. Look in the server's error log at the time of the request.".into()
        } else {
            "Correct the address in the link. If the page has moved, also send the old address on to the new one, for people who saved it and for search engines. If the page is gone for good, remove the link.".into()
        },
        fix_code: before_after(&before, &format!("<a href=\"/the-right-address\">{}</a>", clean(text))),
    }
}

fn attribute_url(url: &Url) -> String {
    cap(url.path(), 200).replace('"', "%22")
}

// ---- scripts and network ----

fn failed_file(page: &Url, r: &Request, n: usize) -> Draft {
    let name = file_name(&r.asked);
    let (what, impact) = match r.kind.as_str() {
        "Script" => ("script", "Whatever this script was meant to do does not happen, for example opening a menu, checking a form or counting visits."),
        "Stylesheet" => ("stylesheet", "The parts of the page this file describes are shown without their colours, sizes and positions."),
        "Font" => ("font", "The text appears in another typeface than the one you chose, and every visit waits for a file that never comes."),
        "Image" => ("picture", "A picture that belongs to the design of the page is missing."),
        _ => ("request", "The page asked your server for data and got an error, so what depends on that data is missing or does not work."),
    };
    let title = match (n, what) {
        (1, "request") => format!("The page asks your server for {name} and gets an error ({})", r.status),
        (1, _) => format!("The {what} {name} is missing from your site ({})", r.status),
        _ => format!("{n} files the page needs do not load, for example the {what} {name}"),
    };
    let missing = r.status < 500;
    Draft {
        title: if missing { title } else { title.replace("is missing from your site", "fails to load from your site") },
        description: format!("The page asks for this {what} every time it is opened, and the server answers {}.", answer(r.status)),
        impact: impact.into(),
        evidence: vec![format!("Request: {} {}", r.method, cap(&r.asked, 400)), format!("Answer of the server: {} (the same in two visits)", answer(r.status))],
        steps: steps(page, [
            "Press F12, choose the Network tab and reload the page.".to_string(),
            format!("Look for the red line {name}. Its status is {}.", r.status),
        ]),
        fix: if missing {
            "Put the file back at this address. If it is no longer needed, remove the line that asks for it. After a new version of the site this often means that an old page still names an old file.".into()
        } else {
            "The server fails on this request. Look in the server's error log at the time of the request.".into()
        },
        fix_code: match r.kind.as_str() {
            "Script" => Some(format!("<!-- Correct this address, or remove the line -->\n<script src=\"{}\"></script>", cap(&r.asked, 300))),
            "Stylesheet" => Some(format!("<!-- Correct this address, or remove the line -->\n<link rel=\"stylesheet\" href=\"{}\">", cap(&r.asked, 300))),
            _ => None,
        },
    }
}

fn script(page: &Url, e: &ScriptError, own: bool, n: usize) -> Draft {
    let message = clean(&e.message);
    let file = if e.file == page.as_str() { "the page itself".to_string() } else { file_name(&e.file) };
    let title = if n == 1 {
        format!("A script on the page stops with an error: {}", quoted(&message, 90))
    } else {
        format!("Scripts on the page stop with {n} different errors, for example {}", quoted(&message, 70))
    };
    let owner = if own {
        String::new()
    } else {
        let host = Url::parse(&e.file).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default();
        format!(" The script comes from {host}, another party your page uses.")
    };
    let (fix, code) = script_fix(&message, &file, e.line, own);
    Draft {
        title,
        description: format!("The browser stops {file} at line {} because of this error, each time the page is opened.{owner}", e.line),
        impact: "What the script should have done after that line does not happen. Depending on the script, a button, a form, a menu or the counting of visits may not work, and visitors get no message about it.".into(),
        evidence: vec![format!("Error: {}", cap(&message, 400)), format!("File: {}, line {}, column {}", cap(&e.file, 300), e.line, e.column), "Seen in two separate visits, before anything was clicked.".into()],
        steps: steps(page, ["Press F12 and choose the Console tab.".to_string(), "Reload the page: the error is shown in red, with the file and line on the right.".into()]),
        fix,
        fix_code: code,
    }
}

fn between<'a>(s: &'a str, a: &str, b: &str) -> Option<&'a str> {
    let rest = &s[s.find(a)? + a.len()..];
    Some(&rest[..rest.find(b)?])
}

fn is_name(s: &str) -> bool {
    !s.is_empty() && s.len() < 60 && s.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '$')
}

/// Advice that fits the error, for the kinds of error that have one usual cause.
fn script_fix(message: &str, file: &str, line: u64, own: bool) -> (String, Option<String>) {
    if !own {
        return ("Update the code of this other party to its current version, or ask them about the error. If you no longer use it, remove it from the page.".into(), None);
    }
    let at = format!("{file}, line {line}");
    if let Some(name) = message.strip_prefix("ReferenceError: ").and_then(|m| m.strip_suffix(" is not defined")).filter(|n| is_name(n)) {
        return (
            format!("“{name}” is used before it exists. Either the file that defines it is missing, or it is loaded after the script that uses it."),
            Some(format!("<!-- The file that defines {name} has to come first -->\n<script src=\"the-file-that-defines-{name}.js\"></script>\n<script src=\"{file}\"></script>")),
        );
    }
    let property = between(message, "(reading '", "')").or_else(|| between(message, "(setting '", "')")).filter(|p| is_name(p));
    if let (true, Some(property)) = (message.contains("of null") || message.contains("of undefined"), property) {
        return (
            format!("The script expects something that is not on this page, and then uses its “{property}”. Check that it is there first. If the script is meant for another page, load it only there."),
            Some(format!("// {at}\n// Before\nthing.{property}\n\n// After\nif (thing) {{\n  thing.{property}\n}}")),
        );
    }
    if message.starts_with("SyntaxError") {
        return ("The browser cannot read this script at all, so none of it runs. Look at the line above for a missing bracket or quotation mark, or for an HTML page that is sent in place of the script.".into(), None);
    }
    (format!("Open {at}, and look at what that line expects and does not get. The Console in the browser shows the steps that led there."), None)
}

fn mixed(page: &Url, url: &str, kind: &str, blocked: bool, n: usize) -> Draft {
    let name = file_name(url);
    let title = match (blocked, n) {
        (true, 1) => format!("Browsers refuse to load {name}, because the page asks for it without encryption"),
        (true, _) => format!("Browsers refuse to load {n} files, because the page asks for them without encryption"),
        (false, _) => format!("The secure page uses {} without encryption, for example {name}", plural(n, "file", "files")),
    };
    let secure = url.replacen("http://", "https://", 1);
    Draft {
        title,
        description: format!("The page itself is opened over https, and it asks for this {} over http.", if kind.is_empty() { "file".to_string() } else { clean(kind).to_lowercase() }),
        impact: if blocked {
            "Browsers block such a request to protect the visitor, so whatever the file was for is missing from the page.".into()
        } else {
            "Anybody on the same network can see or change this file on its way to the visitor.".into()
        },
        evidence: vec![format!("Address: {}", cap(url, 400)), format!("Chrome: {}", if blocked { "blocked as mixed content" } else { "mixed content" })],
        steps: steps(page, ["Press F12 and choose the Console tab.".to_string(), "Reload the page and look for the message that starts with “Mixed Content”.".into()]),
        fix: "Ask for the file over https. If its server does not offer https, move the file to your own site.".into(),
        fix_code: before_after(&cap(url, 300), &cap(&secure, 300)),
    }
}

// ---- security ----

fn headers(page: &Url, missing: &[&'static str]) -> Draft {
    let lines: Vec<String> = missing
        .iter()
        .map(|h| {
            match *h {
                "Strict-Transport-Security" => "Strict-Transport-Security: makes browsers use the encrypted address every time",
                "Content-Security-Policy" => "Content-Security-Policy: limits which scripts may run, if somebody manages to add one",
                "X-Frame-Options" => "X-Frame-Options: stops other sites from showing yours inside theirs to mislead visitors",
                _ => "X-Content-Type-Options: stops browsers from treating a file as something it is not",
            }
            .to_string()
        })
        .collect();
    let code: Vec<&str> = missing
        .iter()
        .map(|h| match *h {
            "Strict-Transport-Security" => "Strict-Transport-Security: max-age=31536000",
            "Content-Security-Policy" => "Content-Security-Policy-Report-Only: default-src 'self'",
            "X-Frame-Options" => "X-Frame-Options: SAMEORIGIN",
            _ => "X-Content-Type-Options: nosniff",
        })
        .collect();
    let trial = if missing.contains(&"Content-Security-Policy") {
        " Start the Content-Security-Policy in report-only mode, as below: it blocks nothing, and the browser's Console shows what it would block."
    } else {
        ""
    };
    Draft {
        title: format!("The site leaves {} of the browser's safety settings switched off", if missing.len() == 1 { "one".to_string() } else { missing.len().to_string() }),
        description: format!("A site can tell browsers to be stricter, with a line in the server's answer. These lines are missing:\n{}", lines.join("\n")),
        impact: "Nothing is broken today. These settings limit the damage when something else goes wrong, and security reviews and customers' questionnaires ask for them.".into(),
        evidence: vec![format!("Missing from the server's answer: {}", missing.join(", "))],
        steps: steps(page, [
            "Press F12, choose the Network tab and reload the page.".to_string(),
            "Click the first line and look under Response Headers.".into(),
        ]),
        fix: format!("Add the lines in the settings of your web server or hosting.{trial}"),
        fix_code: Some(code.join("\n")),
    }
}

fn day(seconds: f64) -> String {
    // Days since 1970 to a calendar date (Howard Hinnant's method).
    let z = (seconds / 86_400.0).floor() as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let year = yoe + era * 400 + i64::from(m <= 2);
    const MONTHS: [&str; 12] =
        ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    format!("{d} {} {year}", MONTHS[(m - 1) as usize])
}

const SEE_CERTIFICATE: &str = "Click the icon to the left of the address, then “Connection is secure” and “Certificate is valid”.";

fn certificate_ends(page: &Url, c: &Certificate, now: f64) -> Draft {
    let days = ((c.to - now) / 86_400.0).floor().max(0.0) as usize;
    let left = if days == 0 { "in less than a day".to_string() } else { format!("in {}", plural(days, "day", "days")) };
    Draft {
        title: format!("The site's security certificate ends {left}, on {}", day(c.to)),
        description: "The certificate is what lets browsers open the site over https. Certificates are normally renewed automatically well before they end; this one has not been.".into(),
        impact: "If it is not renewed in time, every visitor gets a full-page warning that the connection is not private, and most browsers will not simply let them through.".into(),
        evidence: vec![format!("Issued to: {}", c.subject), format!("Issued by: {}", c.issuer), format!("Valid from {} to {}", day(c.from), day(c.to))],
        steps: steps(page, [SEE_CERTIFICATE.to_string(), "Look at the date under “Expires on”.".into()]),
        fix: "Renew the certificate now, and find out why the automatic renewal did not happen. Ask your hosting company if they manage it for you.".into(),
        fix_code: Some("# With certbot, on the server:\nsudo certbot renew --dry-run   # shows why the renewal fails\nsudo certbot renew".into()),
    }
}

fn bad_certificate(page: &Url, error: &str, c: Option<&Certificate>, now: f64) -> Draft {
    let host = page.host_str().unwrap_or("").to_string();
    let expired = c.is_some_and(|c| c.to > 0.0 && c.to < now);
    let (title, description, fix, command) = if expired {
        let to = c.map(|c| day(c.to)).unwrap_or_default();
        (
            format!("Browsers warn visitors away: the security certificate of {host} ended on {to}"),
            "The certificate that lets browsers open the site over https is past its last day.".to_string(),
            "Renew the certificate, and find out why the automatic renewal did not happen. Ask your hosting company if they manage it for you.",
            "sudo certbot certificates   # which names and dates\nsudo certbot renew".to_string(),
        )
    } else if error.contains("COMMON_NAME") {
        (
            format!("Browsers warn visitors away: the security certificate is not for {host}"),
            format!("The server shows a certificate that was made for another name{}.", c.map(|c| format!(" ({})", c.subject)).unwrap_or_default()),
            "Get a certificate that includes this name. Certificates can hold several names, for example with and without www.",
            format!("sudo certbot certificates   # the names it has now\n# List every name the site uses, the ones it has now and the missing one:\nsudo certbot --expand -d www.example.com -d {host}"),
        )
    } else {
        (
            format!("Browsers warn visitors away: they do not accept the security certificate of {host}"),
            "The server shows a certificate that browsers do not trust, for example because it was not issued by a recognised authority.".to_string(),
            "Install a certificate from a recognised authority. Let's Encrypt gives them out for free, and most hosting companies can switch this on for you.",
            format!("sudo certbot -d {host}"),
        )
    };
    let mut evidence = vec![format!("Chrome: {}", clean(error))];
    if let Some(c) = c {
        evidence.push(format!("Issued to: {}", c.subject));
        evidence.push(format!("Issued by: {}", c.issuer));
        evidence.push(format!("Valid from {} to {}", day(c.from), day(c.to)));
    }
    Draft {
        title,
        description,
        impact: "Every visitor sees a full-page warning that the connection is not private in place of your site. Until this is repaired, nothing else on the site matters, so we stopped here.".into(),
        evidence,
        steps: vec![open_page(page), "The browser shows a warning page. Click Advanced to read the reason.".into()],
        fix: fix.into(),
        fix_code: Some(format!("# With certbot, on the server:\n{command}")),
    }
}

fn not_encrypted(page: &Url) -> Draft {
    let host = page.host_str().unwrap_or("").to_string();
    Draft {
        title: format!("{host} opens without encryption, and browsers mark it “Not secure”"),
        description: "The site answers over plain http and does not send visitors on to https.".into(),
        impact: "Anybody on the same network can read what visitors look at and type, and can change the page on its way to them. The words “Not secure” next to the address also put people off.".into(),
        evidence: vec![format!("Address after opening: {}", cap(page.as_str(), 300))],
        steps: steps(page, ["Look to the left of the address: it says “Not secure”.".to_string()]),
        fix: "Switch on https (Let's Encrypt certificates are free, and most hosting companies offer it with one click), and send every http address on to its https one.".into(),
        fix_code: Some(format!("# nginx\nserver {{\n  listen 80;\n  server_name {host};\n  return 301 https://$host$request_uri;\n}}")),
    }
}

fn key(name: &str, masked: &str, file: &str, line: usize, n: usize) -> Draft {
    let a = if name.starts_with(['A', 'O']) { "An" } else { "A" };
    let title = if n == 1 { format!("{a} {name} can be read in the site's public code") } else { format!("{n} secret keys can be read in the site's public code, among them {} {name}", a.to_lowercase()) };
    Draft {
        title,
        description: format!("Everybody who opens the site can find what looks like {} {name} in its source. We show only how it begins, and we did not try it, so we do not know whether it still works.", a.to_lowercase()),
        impact: "If the key works, whoever finds it can use the account behind it in your name, which can cost money or expose customers' data. Automated programs search public sites for keys like this.".into(),
        evidence: vec![format!("Found in: {}", cap(file, 300)), format!("Line: {line}"), format!("Begins with: {masked}")],
        steps: vec![format!("Open {} in Chrome.", cap(file, 220)), format!("Press Ctrl+F and search for {}.", quoted(masked.split('•').next().unwrap_or(""), 30))],
        fix: "First make a new key at the service it belongs to and switch the old one off; removing it from the page alone is not enough. Then keep the new key on your server, and let the page ask your server for what it needs.".into(),
        fix_code: Some("// Before, in the page: the key is public\nfetch(serviceUrl, { headers: { Authorization: `Bearer ${KEY}` } })\n\n// After, in the page: your own server adds the key\nfetch(\"/api/your-endpoint\")".into()),
    }
}

// ---- speed ----

fn on_screen(screen: Screen) -> &'static str {
    match screen {
        Screen::Desktop => "on a computer screen",
        Screen::Phone => "on a phone-sized screen",
    }
}

fn slow(page: &Url, s: &crate::facts::Speed, file: Option<&Request>, e: &Element, screen: Screen) -> Draft {
    let what = match (file, e.tag.as_str()) {
        (Some(f), _) => format!("the picture {}", file_name(&f.asked)),
        (None, "") => "the largest part of the first screen".to_string(),
        (None, _) if !e.text.is_empty() => format!("the text {}", quoted(&e.text, 50)),
        (None, tag) => format!("the largest part of the first screen (a {tag})"),
    };
    let mut evidence = vec![
        format!("Main content visible after {}, {}", seconds(s.lcp), on_screen(screen)),
        format!("First answer of the server after {}", seconds(s.first_byte)),
    ];
    if let Some(f) = file {
        evidence.push(format!("Picture: {} ({}), loaded from {} to {}", cap(&f.asked, 250), size(f.bytes), seconds(s.lcp_file_start), seconds(s.lcp_file_end)));
    }
    if !s.blocking.is_empty() {
        evidence.push(format!("Files the page waits for before it shows anything: {}", s.blocking.iter().map(|b| file_name(b)).collect::<Vec<_>>().join(", ")));
    }
    // The advice goes with the largest part of the wait.
    let loading = (s.lcp_file_end - s.lcp_file_start).max(0.0);
    let (fix, code) = if s.first_byte > s.lcp * 0.4 {
        ("Most of the wait is for the server's first answer. Keep a ready-made copy of the page (a cache), and look for slow database queries or an overloaded hosting plan.".to_string(), None)
    } else if let Some(f) = file.filter(|_| loading > s.lcp * 0.3) {
        (
            format!("Most of the wait is for this picture ({}). Save it at the size it is shown, in a modern format such as WebP or AVIF, and let the browser fetch it first.", size(f.bytes)),
            before_after(&shorten_html(&e.open, HTML), &with_attribute(&shorten_html(&e.open, HTML), "fetchpriority=\"high\"")),
        )
    } else if file.is_some() && s.lcp_file_start > s.lcp * 0.4 {
        (
            "The picture itself loads quickly, but the browser hears about it late. Name it at the top of the page, and do not mark it as lazy.".to_string(),
            file.map(|f| format!("<link rel=\"preload\" as=\"image\" href=\"{}\">", cap(&f.asked, 300))),
        )
    } else {
        (
            "The browser waits for scripts and stylesheets before it can show the content. Load scripts that are not needed at once with “defer”, and remove the ones that are not used.".to_string(),
            s.blocking.first().filter(|b| b.contains(".js")).map(|b| format!("<!-- Before -->\n<script src=\"{0}\"></script>\n\n<!-- After -->\n<script src=\"{0}\" defer></script>", cap(b, 250))),
        )
    };
    Draft {
        title: format!("The page takes {} to show its main content", seconds(s.lcp)),
        description: format!("It took {} until {what} was visible. Google calls up to 2.5 seconds good and more than 4 seconds poor.", seconds(s.lcp)),
        impact: "Visitors look at an unfinished page while they wait, and some give up. We measured over a fast connection; over a mobile network it usually takes longer. Google also uses this measure in its ranking.".into(),
        evidence,
        steps: steps(page, ["Press F12, choose the Lighthouse tab and click “Analyze page load”.".to_string(), "Look at “Largest Contentful Paint”.".into()]),
        fix,
        fix_code: code,
    }
}

fn jumps(page: &Url, shift: f64, e: &Element, screen: Screen) -> Draft {
    let moved = if e.tag.is_empty() { String::new() } else { " The element below moved the most.".into() };
    Draft {
        title: "The page jumps while it loads".into(),
        description: format!("Parts of the page move after they are already visible. The layout shift score is {shift:.2} {}; Google calls up to 0.1 good and more than 0.25 poor.{moved}", on_screen(screen)),
        impact: "People lose the line they were reading, or tap the wrong thing because the button moved at the last moment. Google also uses this measure in its ranking.".into(),
        evidence: vec![format!("Layout shift score: {shift:.2}, before anything was clicked or scrolled")],
        steps: steps(page, [
            if screen == Screen::Phone { PHONE_VIEW.to_string() } else { "Press F12.".to_string() },
            "Choose the Lighthouse tab, click “Analyze page load” and look at “Cumulative Layout Shift”.".into(),
        ]),
        fix: "Keep room free for what arrives late: give pictures, videos and embedded parts a width and height, and do not add banners above content that is already there.".into(),
        fix_code: Some(if e.tag == "img" {
            let open = shorten_html(&e.open, HTML);
            before_after(&open, &with_attribute(&open, &format!("width=\"{:.0}\" height=\"{:.0}\"", e.rect.w, e.rect.h))).unwrap_or_default()
        } else {
            "/* keep the room before the content arrives */\n.the-part-that-arrives-late {\n  min-height: 300px;\n}".into()
        }),
    }
}

fn heavy_picture(page: &Url, bytes: u64, url: &str, sizes: Option<(f64, f64, f64, f64)>, e: &Element, n: usize) -> Draft {
    let name = file_name(url);
    let title = if n == 1 { format!("The picture {name} is {}, far more than a web page needs", size(bytes)) } else { format!("{n} pictures are larger than 1 MB, for example {name} with {}", size(bytes)) };
    let mut evidence = vec![format!("Picture: {}", cap(url, 400)), format!("Downloaded: {}", size(bytes))];
    let mut shown_at = String::new();
    if let Some((nw, nh, w, h)) = sizes.filter(|s| s.0 > 0.0 && s.2 > 0.0) {
        evidence.push(format!("The file is {nw:.0} by {nh:.0} pixels and is shown at {w:.0} by {h:.0}"));
        if nw > w * 2.2 {
            shown_at = format!(" The file has {nw:.0} pixels across and is shown at {w:.0}; {:.0} is enough, also for sharp screens.", w * 2.0);
        }
    }
    Draft {
        title,
        description: format!("Every new visitor downloads {} for this one picture.{shown_at}", size(bytes)),
        impact: "The page takes longer to appear, above all on a phone, and visitors who pay for their data by the megabyte pay for it.".into(),
        evidence,
        steps: steps(page, ["Press F12, choose the Network tab, click “Img” and reload the page.".to_string(), format!("Click the Size column to sort, and look for {name}.")]),
        fix: "Save the picture at the size it is shown and in a modern format such as WebP or AVIF. Photos rarely need more than 300 KB.".into(),
        fix_code: Some(match sizes.filter(|s| s.2 > 0.0) {
            Some((_, _, w, _)) if !e.open.is_empty() => format!("# makes a smaller copy, twice the width it is shown at\ncwebp -q 80 -resize {:.0} 0 {} -o {}.webp", w * 2.0, shell_name(&name), shell_name(name.rsplit_once('.').map_or(&name, |(a, _)| a))),
            _ => format!("cwebp -q 80 {} -o {}.webp", shell_name(&name), shell_name(name.rsplit_once('.').map_or(&name, |(a, _)| a))),
        }),
    }
}

/// A file name somebody may paste into a terminal: only harmless characters.
fn shell_name(name: &str) -> String {
    let safe: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '_' }).collect();
    safe.trim_start_matches('-').to_string()
}

fn heavy_page(page: &Url, bytes: u64, parts: &[(String, u64)]) -> Draft {
    let list: Vec<String> = parts.iter().filter(|(_, b)| *b >= 50_000).take(5).map(|(k, b)| format!("{}: {}", kind_words(k), size(*b))).collect();
    Draft {
        title: format!("Opening the page downloads {}", size(bytes)),
        description: format!("A new visitor downloads {} before the page is complete, not counting video and sound.", size(bytes)),
        impact: "The page is slow to complete on a phone or a weak connection, and visitors who pay for their data by the megabyte pay for it.".into(),
        evidence: std::iter::once(format!("Total: {}", size(bytes))).chain(list).collect(),
        steps: steps(page, ["Press F12, choose the Network tab, tick “Disable cache” and reload the page.".to_string(), "Scroll to the end of the page and read “transferred” at the bottom of the panel.".into()]),
        fix: "Start with the largest group above. Make pictures smaller, load those further down the page only when they are needed (loading=\"lazy\"), and remove scripts that are not used.".into(),
        fix_code: Some("<img src=\"photo.webp\" width=\"800\" height=\"600\" loading=\"lazy\" alt=\"…\">".into()),
    }
}

fn kind_words(kind: &str) -> &str {
    match kind {
        "Image" => "Pictures",
        "Script" => "Scripts",
        "Stylesheet" => "Stylesheets",
        "Font" => "Fonts",
        "Document" => "Pages",
        "XHR" | "Fetch" => "Data",
        _ => "Other",
    }
}

// ---- search ----

fn no_title(page: &Url, h1: &str, n: usize) -> Draft {
    let words = if clean(h1).is_empty() { "What the page is about, and your name".to_string() } else { attribute(h1) };
    Draft {
        title: if n == 1 { format!("The page {} has no title", path_of(page)) } else { format!("{n} pages have no title, for example {}", path_of(page)) },
        description: "The page has no <title>, or an empty one. The title is the line on the browser tab and the blue line in search results.".into(),
        impact: "In search results and shared links people see a bare address, or words a search engine picked. With several tabs open they cannot find yours.".into(),
        evidence: vec!["Title: (empty)".into()],
        steps: steps(page, ["Look at the browser tab: it shows the address where the title should be.".to_string()]),
        fix: "Give every page its own title of up to about 60 characters: what the page is about first, then your name.".into(),
        fix_code: Some(format!("<title>{words}</title>")),
    }
}

fn no_description(page: &Url, n: usize) -> Draft {
    Draft {
        title: if n == 1 { format!("The page {} has no description for search results", path_of(page)) } else { format!("{n} pages have no description for search results") },
        description: "The page has no <meta name=\"description\">. Search engines can show that text under the title of the page.".into(),
        impact: "Without it, the search engine picks some words from the page, which may be a menu or a cookie notice. You lose the one place where you can say in search results why people should click.".into(),
        evidence: vec!["<meta name=\"description\">: (missing or empty)".into()],
        steps: steps(page, ["Right-click an empty part of the page and choose View page source.".to_string(), "Press Ctrl+F and search for name=\"description\": it is not there, or it is empty.".into()]),
        fix: "Write one or two sentences for each page, up to about 155 characters, that say what the visitor finds there.".into(),
        fix_code: Some("<meta name=\"description\" content=\"Say here in one or two sentences what this page offers.\">".into()),
    }
}

fn same(page: &Url, what: &str, words: &str, n: usize) -> Draft {
    let example = if what == "title" { "<title>What this page is about | Your name</title>".to_string() } else { "<meta name=\"description\" content=\"What the visitor finds on this page, and only here.\">".into() };
    Draft {
        title: format!("{n} different pages have the same {what}: {}", quoted(words, 70)),
        description: format!("These pages have different content, but tell search engines the same {what}."),
        impact: if what == "title" {
            "In search results the pages look the same, so people cannot tell which one they need, and search engines may show the wrong one.".into()
        } else {
            "In search results the pages describe themselves with the same words, so people cannot tell which one they need.".into()
        },
        evidence: vec![format!("{}: {}", capital(what), quoted(words, 300))],
        steps: vec![open_page(page), if what == "title" { "Read the title on the browser tab.".into() } else { "Right-click the page, choose View page source and search for name=\"description\".".into() }, "Do the same on the other pages listed here: it is the same text.".into()],
        fix: format!("Give each page a {what} of its own that says what is different about it."),
        fix_code: Some(example),
    }
}

#[cfg(test)]
mod tests;
