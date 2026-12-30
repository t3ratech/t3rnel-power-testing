//! Whether what we were given is the site at all. A wall against robots, a parked name or an empty page says nothing
//! about the site, so nothing is said about it.

use crate::facts::Load;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unusable {
    /// The site, or something in front of it, does not let us in.
    Blocked,
    /// The server has no page there, or only an error.
    Unreachable,
    /// Nothing to look at: no content, a parked name, or a server that was never set up.
    Empty,
}

impl Unusable {
    pub fn reason(self) -> &'static str {
        match self {
            Self::Blocked => "blocked",
            Self::Unreachable => "unreachable",
            Self::Empty => "empty",
        }
    }
}

const WALLS: &[&str] = &[
    "just a moment...", "attention required! | cloudflare", "checking your browser", "verify you are human", "verifying you are human",
    "are you a robot", "are you human", "robot check", "pardon our interruption", "access denied", "access to this page has been denied",
    "request unsuccessful. incapsula", "security check", "ddos protection", "one more step", "unusual traffic", "you have been blocked",
    "bot verification", "please enable js and disable any ad blocker", "403 forbidden", "human verification",
];

const PARKED: &[&str] = &[
    "domain is for sale", "domain may be for sale", "buy this domain", "this domain is parked", "domain is parked", "parked free",
    "domain has expired", "this domain has been registered", "domain name is for sale", "make an offer on this domain", "hugedomains",
    "sedo domain parking", "this web page is parked", "future home of something quite cool",
];

const NOT_SET_UP: &[&str] = &[
    "welcome to nginx!", "apache2 ubuntu default page", "apache2 debian default page", "test page for the apache", "iis windows server",
    "it works!", "default web site page", "account suspended", "this account has been suspended", "index of /", "site not found",
    "there isn't a github pages site here", "no such app", "domain not configured", "project not found",
];

/// Short pages only: a long article may well mention any of these phrases.
fn says(load: &Load, phrases: &[&str]) -> bool {
    let title = load.page.title.trim().to_lowercase();
    let text = load.page.text.to_lowercase();
    let short = text.chars().count() < 1500;
    phrases.iter().any(|p| title.starts_with(p) || (short && text.contains(p)))
}

pub fn unusable(load: &Load) -> Option<Unusable> {
    let challenged = load.headers.get("cf-mitigated").is_some_and(|v| v == "challenge");
    let wall = challenged || matches!(load.status, 401 | 403 | 405 | 406 | 429 | 503 | 999) || says(load, WALLS);
    if wall {
        return Some(Unusable::Blocked);
    }
    if load.status >= 400 {
        return Some(Unusable::Unreachable);
    }
    let words = load.page.text.trim().chars().count();
    if says(load, PARKED) || says(load, NOT_SET_UP) || (words < 20 && load.page.seen == 0) {
        return Some(Unusable::Empty);
    }
    None
}

/// Some sites answer 404 and then show the right page all the same. A link is called broken only when the visitor is
/// told so too, or sees next to nothing.
pub fn shows_an_error_page(load: &Load) -> bool {
    const SAID: &[&str] = &[
        "404", "410", "500", "502", "504", "not found", "can't be found", "can’t be found", "cannot be found", "could not be found",
        "couldn't find", "couldn’t find", "doesn't exist", "doesn’t exist", "does not exist", "no longer exists", "no longer available",
        "page is missing", "went wrong", "server error", "bad gateway", "error", "oops",
    ];
    let title = load.page.title.to_lowercase();
    let start: String = load.page.text.to_lowercase().chars().take(2000).collect();
    let words = start.trim().chars().count();
    words < 40 || SAID.iter().any(|s| title.contains(s) || start.contains(s))
}
