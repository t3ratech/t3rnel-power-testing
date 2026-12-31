//! The rules. Each looks at one load of a page and names what is wrong with it; a problem is real once two loads
//! agree. A rule that could be mistaken is written to miss a problem and not to invent one.

pub mod contrast;
mod usable;
mod words;

pub use usable::{shows_an_error_page, unusable, Unusable};

use crate::facts::{Element, FoundKey, Load, PaleText, Picture, Rect, Screen, Speed};
use crate::loadlog::{Certificate, Mixed, Request, ScriptError};
use crate::model::{Kind, Severity};
use crate::site::Site;
use std::time::{SystemTime, UNIX_EPOCH};
use url::Url;

pub struct Check {
    pub id: &'static str,
    pub kind: Kind,
    /// Between problems of the same severity, the more useful one to its owner is told first (0 to 9).
    pub useful: u32,
}

const fn check(id: &'static str, kind: Kind, useful: u32) -> Check {
    Check { id, kind, useful }
}

pub const CHECKS: &[Check] = &[
    check("SEC-001", Kind::Security, 9),
    check("SEC-010", Kind::Security, 9),
    check("SEC-011", Kind::Security, 8),
    check("PRES-004", Kind::Content, 7),
    check("PRES-005", Kind::Content, 5),
    check("NET-006", Kind::Security, 9),
    check("NET-007", Kind::Security, 8),
    check("NET-002", Kind::Script, 8),
    check("NET-001", Kind::Network, 8),
    check("NET-003", Kind::Security, 7),
    check("PRES-003", Kind::Links, 9),
    check("PRES-001", Kind::Content, 9),
    check("PRES-002", Kind::Content, 9),
    check("UX-010", Kind::Layout, 9),
    check("UX-011", Kind::Layout, 9),
    check("A11Y-002", Kind::Accessibility, 8),
    check("A11Y-003", Kind::Accessibility, 8),
    check("A11Y-011", Kind::Accessibility, 7),
    check("A11Y-004", Kind::Accessibility, 7),
    check("A11Y-001", Kind::Accessibility, 6),
    check("PERF-001", Kind::Speed, 8),
    check("PERF-002", Kind::Speed, 6),
    check("PERF-004", Kind::Speed, 7),
    check("PERF-005", Kind::Speed, 5),
    check("A11Y-005", Kind::Layout, 5),
    check("UX-001", Kind::Search, 7),
    check("SEO-001", Kind::Search, 5),
    check("SEO-004", Kind::Search, 4),
    check("SEO-005", Kind::Search, 3),
    check("A11Y-007", Kind::Accessibility, 3),
    check("NET-005", Kind::Security, 2),
];

pub fn find_check(id: &str) -> &'static Check {
    CHECKS.iter().find(|c| c.id == id).unwrap_or(&CHECKS[CHECKS.len() - 1])
}

#[derive(Debug, Clone)]
pub enum Detail {
    Script { error: ScriptError, own: bool },
    Failed(Request),
    Link { url: Url, status: u16, text: String, in_menu: bool },
    Picture { picture: Picture, status: u16 },
    Field,
    Button,
    LinkName,
    Alt(Picture),
    Pale(PaleText),
    Wide { screen: f64, page: f64 },
    NoPhoneLayout { width: f64 },
    Small { rect: Rect, gap: f64 },
    Slow { speed: Box<Speed>, file: Option<Request> },
    Jumps { speed: Box<Speed> },
    HeavyPicture { bytes: u64, url: String, picture: Option<Picture> },
    HeavyPage { bytes: u64, parts: Vec<(String, u64)> },
    Mixed(Mixed),
    NoTitle { h1: String },
    NoDescription,
    SameTitle(String),
    SameDescription(String),
    NoLanguage { html_tag: String },
    Leftover { what: &'static str, text: String },
    Headers { missing: Vec<&'static str> },
    /// Seconds since 1970 by the clock of this machine, to say how long the certificate still has.
    Certificate { certificate: Certificate, now: f64 },
    BadCertificate { error: String, certificate: Option<Certificate>, now: f64 },
    NotEncrypted,
    Key(FoundKey),
    PasswordSentOpen,
    PasswordInAddress,
    NoPrivacyPolicy { asks: String },
    ThinPrivacyPage { characters: usize },
}

#[derive(Debug, Clone)]
pub struct Sighting {
    pub check: &'static str,
    /// The same thing has the same key in every load of the page.
    pub key: String,
    pub severity: Severity,
    pub page: Url,
    pub screen: Screen,
    pub element: Option<Element>,
    /// The worst example is the one a problem is explained with.
    pub weight: f64,
    pub detail: Detail,
}

pub fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

struct Found<'a> {
    load: &'a Load,
    out: Vec<Sighting>,
}

impl Found<'_> {
    fn add(&mut self, check: &'static str, severity: Severity, key: impl Into<String>, weight: f64, detail: Detail) -> &mut Sighting {
        self.out.push(Sighting {
            check,
            key: key.into(),
            severity,
            page: self.load.url.clone(),
            screen: self.load.screen,
            element: None,
            weight,
            detail,
        });
        self.out.last_mut().expect("just added")
    }

    fn at(&mut self, check: &'static str, severity: Severity, element: &Element, weight: f64, detail: Detail) {
        self.add(check, severity, element.path.join(" "), weight, detail).element = Some(element.clone());
    }
}

/// Everything one load of a page shows. `home` is true for the first page, where what holds for the whole site is
/// judged.
pub fn page(load: &Load, site: &Site, home: bool) -> Vec<Sighting> {
    let mut found = Found { load, out: vec![] };
    scripts(&mut found, site);
    requests(&mut found, site);
    pictures(&mut found);
    names(&mut found);
    colours(&mut found);
    phone(&mut found);
    speed(&mut found);
    weight(&mut found);
    search(&mut found);
    leftovers(&mut found);
    keys(&mut found);
    accounts(&mut found);
    privacy(&mut found);
    if home {
        encryption(&mut found, now());
    }
    found.out
}

/// Errors that say more about our browser (no camera, no sound, no web sockets) or about a hiccup on the way than
/// about the site.
fn is_noise(message: &str) -> bool {
    const NOISE: &[&str] = &[
        "resizeobserver", "script error", "aborterror", "notallowederror", "the play() request", "play() failed", "user aborted",
        "failed to fetch", "networkerror", "load failed", "network error", "network request failed", "timeout", "timed out",
        "websocket", "rtcpeerconnection", "webtransport", "webgl", "gpu", "serviceworker", "service worker",
        "notification", "pushmanager", "clipboard", "geolocation", "permission", "quotaexceeded", "indexeddb", "speechsynthesis",
        "mediadevices", "notsupportederror", "extension", "recaptcha", "turnstile", "blocked by client", "err_blocked",
        "loading chunk", "loading css chunk", "dynamically imported module", "importing a module script failed",
    ];
    let m = message.to_lowercase();
    m.trim().is_empty() || m == "uncaught" || m.starts_with("[object") || NOISE.iter().any(|n| m.contains(n))
}

fn scripts(f: &mut Found, site: &Site) {
    let stopped: Vec<&str> = f.load.requests.iter().filter(|r| r.ours).map(|r| r.url.as_str()).collect();
    for error in &f.load.errors {
        // With a script missing because we stopped it, whatever fails after that is our doing.
        if is_noise(&error.message) || stopped.iter().any(|u| u.contains(".js")) {
            continue;
        }
        if !error.file.starts_with("http") {
            continue;
        }
        let own = site.owns(&error.file);
        let severity = if own { Severity::High } else { Severity::Medium };
        let key = format!("{}|{}", without_numbers(&error.message), without_query(&error.file));
        f.add("NET-002", severity, key, if own { 2.0 } else { 1.0 }, Detail::Script { error: error.clone(), own });
    }
}

fn without_numbers(s: &str) -> String {
    s.chars().filter(|c| !c.is_ascii_digit()).collect()
}

fn without_query(s: &str) -> &str {
    s.split(['?', '#']).next().unwrap_or(s)
}

/// The server says the thing is not there, or that it broke. A refusal (401, 403, 429, 503) may be meant for us only.
pub fn is_broken(status: u16) -> bool {
    matches!(status, 404 | 410 | 500 | 502 | 504)
}

fn requests(f: &mut Found, site: &Site) {
    for r in &f.load.requests {
        let url = r.asked.as_str();
        if r.ours || !site.owns(url) || url.contains("/cdn-cgi/") || url.contains("favicon") || without_query(url).ends_with(".map") {
            continue;
        }
        let severity = match (r.kind.as_str(), r.status) {
            ("Script" | "Stylesheet", s) if is_broken(s) => Severity::High,
            ("XHR" | "Fetch", 500 | 502 | 504) => Severity::High,
            ("Font", s) if is_broken(s) => Severity::Medium,
            // Pictures in the page itself have a check of their own; this is one from a stylesheet.
            ("Image", s) if is_broken(s) && !f.load.page.pictures.iter().any(|p| same_address(&p.src, url)) => Severity::Medium,
            _ => continue,
        };
        let weight = if severity == Severity::High { 2.0 } else { 1.0 };
        f.add("NET-001", severity, without_query(url).to_string(), weight, Detail::Failed(r.clone()));
    }
    for m in &f.load.mixed {
        let severity = if m.blocked { Severity::High } else { Severity::Medium };
        f.add("NET-003", severity, m.url.clone(), if m.blocked { 2.0 } else { 1.0 }, Detail::Mixed(m.clone()));
    }
}

fn same_address(a: &str, b: &str) -> bool {
    a.split('#').next() == b.split('#').next()
}

fn pictures(f: &mut Found) {
    for p in &f.load.page.pictures {
        if let (true, Some(about)) = (p.broken, &p.about) {
            let request = f.load.requests.iter().rev().find(|r| same_address(&r.asked, &p.src) || same_address(&r.url, &p.src));
            let status = match request {
                Some(r) if r.ours => continue,
                Some(r) if is_broken(r.status) => r.status,
                // An answer that is no picture at all, usually the home page or an error page.
                Some(r) if r.status == 200 && r.done && r.mime.starts_with("text/html") => 200,
                _ => continue,
            };
            let area = about.rect.w * about.rect.h;
            f.add("PRES-001", Severity::Medium, p.src.clone(), area, Detail::Picture { picture: p.clone(), status }).element =
                Some(about.clone());
        } else if let (true, Some(about)) = (p.no_alt, &p.about) {
            if !about.in_control {
                f.at("A11Y-001", Severity::Medium, about, about.rect.w * about.rect.h, Detail::Alt(p.clone()));
            }
        }
    }
}

fn names(f: &mut Found) {
    for n in &f.load.nameless {
        let e = &n.about;
        if !e.shown || e.disabled || e.hidden {
            continue;
        }
        // A menu or header is met by everybody, and a nameless thing with a clue makes the clearest example.
        let weight = f64::from(u8::from(!e.place.is_empty())) + 2.0 * f64::from(u8::from(!e.clue.is_empty() || !e.field.is_empty()));
        match (n.role.as_str(), e.tag.as_str()) {
            ("button", _) => f.at("A11Y-003", Severity::High, e, weight, Detail::Button),
            ("link", _) => f.at("A11Y-011", Severity::High, e, weight, Detail::LinkName),
            (_, "input" | "select" | "textarea") => f.at("A11Y-002", Severity::High, e, weight, Detail::Field),
            _ => {}
        }
    }
}

fn colours(f: &mut Found) {
    for p in &f.load.pale {
        let severity = if p.ratio < 3.0 { Severity::High } else { Severity::Medium };
        f.at("A11Y-004", severity, &p.about, p.needed / p.ratio, Detail::Pale(p.clone()));
    }
}

fn phone(f: &mut Found) {
    if f.load.screen != Screen::Phone {
        return;
    }
    let page = &f.load.page;
    let wide = &page.wide;
    let fits_phones = page.viewport.as_deref().is_some_and(|v| v.to_lowercase().replace(' ', "").contains("width="));
    if !fits_phones {
        if wide.screen >= 800.0 && page.text.chars().count() >= 200 {
            f.add("UX-011", Severity::High, "viewport", 1.0, Detail::NoPhoneLayout { width: wide.screen });
        }
        return;
    }
    if wide.page - wide.screen > 12.0 {
        if let Some(culprit) = wide.culprits.first() {
            let key = "wide".to_string();
            f.add("UX-010", Severity::High, key, wide.page, Detail::Wide { screen: wide.screen, page: wide.page }).element =
                Some(culprit.clone());
        }
    }
    for (i, c) in page.controls.iter().enumerate() {
        let Some(about) = c.about.as_ref().filter(|_| !c.exempt) else { continue };
        let others = page.controls.iter().enumerate().filter(|(j, o)| *j != i && o.layer == c.layer).map(|(_, o)| &o.rect);
        if let Some(gap) = crowded(&c.rect, others) {
            f.at("A11Y-005", Severity::Medium, about, 1000.0 - c.rect.w.min(c.rect.h), Detail::Small { rect: c.rect, gap });
        }
    }
}

/// WCAG 2.2, 2.5.8: a target under 24 by 24 is still fine when a circle of 24 around its middle touches no other
/// target and no other small target's circle. Gives the free space to the nearest one when it is not fine.
fn crowded<'a>(r: &Rect, others: impl Iterator<Item = &'a Rect>) -> Option<f64> {
    if r.w >= 24.0 && r.h >= 24.0 {
        return None;
    }
    let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
    let mut nearest: Option<f64> = None;
    for o in others {
        let dx = (o.x - cx).max(cx - o.x - o.w).max(0.0);
        let dy = (o.y - cy).max(cy - o.y - o.h).max(0.0);
        let to_edge = dx.hypot(dy);
        let small = o.w < 24.0 || o.h < 24.0;
        let to_middle = (o.x + o.w / 2.0 - cx).hypot(o.y + o.h / 2.0 - cy);
        if to_edge < 12.0 || (small && to_middle < 24.0) {
            let gx = (o.x - r.x - r.w).max(r.x - o.x - o.w).max(0.0);
            let gy = (o.y - r.y - r.h).max(r.y - o.y - o.h).max(0.0);
            let gap = gx.hypot(gy);
            nearest = Some(nearest.map_or(gap, |n: f64| n.min(gap)));
        }
    }
    nearest
}

/// Google calls a largest paint over 4 seconds and a shift over 0.25 "poor"; between "good" and that we say nothing.
const SLOW_MS: f64 = 4000.0;
const JUMPY: f64 = 0.25;

fn speed(f: &mut Found) {
    let s = &f.load.speed;
    // Time in which scripts kept the browser busy depends on the computer, and ours is not a fast one: it must be
    // slow without that time as well.
    if s.lcp >= SLOW_MS && s.lcp - s.busy >= 2500.0 {
        let file = f.load.requests.iter().find(|r| same_address(&r.asked, &s.lcp_url)).cloned();
        f.add("PERF-001", Severity::Medium, "lcp", s.lcp, Detail::Slow { speed: Box::new(s.clone()), file }).element = s.lcp_element.clone();
    }
    if s.shift > JUMPY {
        let key = format!("shift {:?}", f.load.screen);
        f.add("PERF-002", Severity::Medium, key, s.shift, Detail::Jumps { speed: Box::new(s.clone()) }).element = s.moved.clone();
    }
}

const HEAVY_PICTURE: u64 = 1_000_000;
const HEAVY_PAGE: u64 = 5_000_000;

fn weight(f: &mut Found) {
    let mut heavy = 0;
    for r in f.load.requests.iter().filter(|r| r.kind == "Image" && r.status == 200 && r.bytes >= HEAVY_PICTURE) {
        heavy += r.bytes;
        let picture = f.load.page.pictures.iter().find(|p| same_address(&p.src, &r.asked)).cloned();
        let element = picture.as_ref().and_then(|p| p.about.clone()).filter(|e| e.shown);
        let detail = Detail::HeavyPicture { bytes: r.bytes, url: r.asked.clone(), picture };
        f.add("PERF-004", Severity::Medium, r.asked.clone(), r.bytes as f64, detail).element = element;
    }
    let mut parts: Vec<(String, u64)> = Vec::new();
    for r in f.load.requests.iter().filter(|r| !matches!(r.kind.as_str(), "Media" | "Ping")) {
        match parts.iter_mut().find(|(k, _)| *k == r.kind) {
            Some((_, n)) => *n += r.bytes,
            None => parts.push((r.kind.clone(), r.bytes)),
        }
    }
    let total: u64 = parts.iter().map(|(_, n)| n).sum();
    // When a few pictures are most of it, they are the problem, and they have been named already.
    if total >= HEAVY_PAGE && heavy * 2 < total {
        parts.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
        f.add("PERF-005", Severity::Medium, "heavy", total as f64, Detail::HeavyPage { bytes: total, parts });
    }
}

/// Pages that ask search engines to stay away need no title or description for them.
pub fn is_for_search(load: &Load) -> bool {
    let header = load.headers.get("x-robots-tag").map(String::as_str).unwrap_or("");
    load.status == 200 && !format!("{} {header}", load.page.robots).to_lowercase().contains("noindex")
}

fn search(f: &mut Found) {
    let page = &f.load.page;
    if crate::text::clean(&page.title).is_empty() {
        f.add("UX-001", Severity::Medium, "title", 1.0, Detail::NoTitle { h1: page.h1.clone() });
    }
    if is_for_search(f.load) && page.description.as_deref().is_none_or(|d| crate::text::clean(d).is_empty()) {
        f.add("SEO-001", Severity::Low, "description", 1.0, Detail::NoDescription);
    }
    if page.lang.is_empty() && !page.html_tag.is_empty() {
        let html_tag = page.html_tag.clone();
        f.add("A11Y-007", Severity::Low, "lang", 1.0, Detail::NoLanguage { html_tag });
    }
}

fn leftovers(f: &mut Found) {
    let page = &f.load.page;
    for s in &page.suspects {
        if let Some(what) = words::leftover(&s.text, page) {
            f.at("PRES-002", Severity::High, &s.about, 1.0, Detail::Leftover { what, text: s.text.clone() });
        }
    }
}

fn keys(f: &mut Found) {
    for k in &f.load.keys {
        let key = format!("{} {}", k.hit.fingerprint, without_query(&k.file));
        f.add("SEC-001", Severity::Critical, key, 1.0, Detail::Key(k.clone()));
    }
}

/// What a password box does with what is typed into it, as far as the page itself says.
fn accounts(f: &mut Found) {
    let load = f.load;
    for field in load.page.forms.iter().filter(|x| x.kind == "password") {
        if load.url.scheme() == "http" || field.action.starts_with("http://") {
            f.at("SEC-010", Severity::High, &field.about, 1.0, Detail::PasswordSentOpen);
        }
        // A form with no address of its own is nearly always sent by a script, so its method says nothing.
        if field.method == "get" && !field.action.is_empty() {
            f.at("SEC-011", Severity::High, &field.about, 1.0, Detail::PasswordInAddress);
        }
    }
}

fn mentions_privacy(text: &str) -> bool {
    const WORDS: &[&str] = &["privacy", "datenschutz", "privacidad", "privacidade", "confidentialit", "riservatezza"];
    let text = text.to_lowercase();
    WORDS.iter().any(|w| text.contains(w))
}

/// A privacy page this short cannot say what is collected, why and who to ask.
const THIN_PRIVACY: usize = 400;

fn privacy(f: &mut Found) {
    let load = f.load;
    let page = &load.page;
    if load.status == 200 && load.url.path().to_lowercase().contains("privacy") {
        let characters = page.text.trim().chars().count();
        if characters < THIN_PRIVACY {
            f.add("PRES-005", Severity::Medium, "thin privacy", 1.0, Detail::ThinPrivacyPage { characters });
        }
        return;
    }
    let Some(field) = page.forms.first() else { return };
    let said = mentions_privacy(&page.text) || page.links.iter().any(|l| mentions_privacy(&l.url) || mentions_privacy(&l.text));
    if !said {
        let asks = field.kind.clone();
        f.add("PRES-004", Severity::Medium, "no privacy", 1.0, Detail::NoPrivacyPolicy { asks }).element = Some(field.about.clone());
    }
}

/// A certificate that has this little of its life left should have been renewed already.
pub fn expires_soon(c: &Certificate, now: f64) -> bool {
    const DAY: f64 = 86_400.0;
    let left = c.to - now;
    c.to > 0.0 && left < (14.0 * DAY).min((c.to - c.from) / 5.0)
}

fn encryption(f: &mut Found, now: f64) {
    let load = f.load;
    if load.url.scheme() == "http" {
        f.add("NET-007", Severity::High, "http", 1.0, Detail::NotEncrypted);
    }
    if let Some(c) = load.certificate.as_ref().filter(|c| expires_soon(c, now)) {
        f.add("NET-006", Severity::High, "certificate", 1.0, Detail::Certificate { certificate: c.clone(), now });
    }
    let missing = missing_headers(load);
    if !missing.is_empty() && load.status == 200 {
        f.add("NET-005", Severity::Low, "headers", missing.len() as f64, Detail::Headers { missing });
    }
}

fn missing_headers(load: &Load) -> Vec<&'static str> {
    let header = |name: &str| load.headers.get(name).map(|v| v.to_lowercase());
    let policy = header("content-security-policy");
    let mut missing = Vec::new();
    if load.url.scheme() == "https" && header("strict-transport-security").is_none() && !always_encrypted(&load.url) {
        missing.push("Strict-Transport-Security");
    }
    if policy.is_none() && !load.page.csp {
        missing.push("Content-Security-Policy");
    }
    if header("x-frame-options").is_none() && !policy.as_deref().is_some_and(|p| p.contains("frame-ancestors")) {
        missing.push("X-Frame-Options");
    }
    if !header("x-content-type-options").is_some_and(|v| v.contains("nosniff")) {
        missing.push("X-Content-Type-Options");
    }
    missing
}

/// Browsers open these endings only over https, whatever the site says.
fn always_encrypted(url: &Url) -> bool {
    let host = url.host_str().unwrap_or("");
    [".dev", ".app", ".page", ".bank", ".new", ".foo", ".zip"].iter().any(|t| host.ends_with(t))
}

#[cfg(test)]
mod tests;
