//! One audit from the first page to the last word.

use crate::address::{AddressPolicy, Guard, Refusal};
use crate::board::{may_release, Board};
use crate::browser::{Browser, OpenError};
use crate::cdp::CdpError;
use crate::facts::{Load, Screen};
use crate::judge::{self, is_broken, shows_an_error_page, unusable, Detail, Sighting, Unusable};
use crate::links::{Checker, Gate};
use crate::model::{Finish, Job, Problem, Severity, State, StoppedBy};
use crate::robots::Robots;
use crate::site::{normal, path_of, Link, Queue, Site};
use crate::text::{clean, fingerprint};
use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use url::Url;

pub struct Options {
    pub chrome: PathBuf,
    /// In place of the usual one, which already says who we are.
    pub user_agent: Option<String>,
    pub addresses: AddressPolicy,
}

/// Who hears about the audit while it runs. Every answer is whether to go on.
pub trait Reporter: Send {
    fn start(&mut self, fingerprint: Option<&str>, final_url: &str, title: &str) -> impl Future<Output = bool> + Send;
    fn progress(&mut self, pages: usize, checking: &str) -> impl Future<Output = bool> + Send;
    fn problem(&mut self, problem: &Problem, picture: Option<&[u8]>) -> impl Future<Output = bool> + Send;
}

/// Why an audit ends before it has looked at every page.
enum End {
    /// Whoever asked for it said stop.
    Told,
    Full,
    /// There is nothing more to look at.
    Complete,
    /// There is no site to say anything about.
    Nothing(State, &'static str),
}

type Step<T = ()> = Result<T, End>;

struct Audit<'a, R> {
    options: &'a Options,
    reporter: &'a mut R,
    guard: Guard,
    client: reqwest::Client,
    gate: Arc<Gate>,
    robots: Robots,
    browser: Option<Browser>,
    launches: usize,
    board: Board,
    queue: Queue,
    checker: Option<Checker>,
    started: Instant,
    limit: Duration,
    max_pages: usize,
    pages: usize,
    no_more_pages: bool,
    error_pages: usize,
    seen_words: Vec<SeenWords>,
}

/// The title or description of a page, to notice another page with the same one.
struct SeenWords {
    check: &'static str,
    words: String,
    page: Url,
    screen: Screen,
    canonical: String,
    text: Option<String>,
}

/// None when the reporter said stop: then nothing more is to be said, not even goodbye.
pub async fn run<R: Reporter>(job: &Job, options: &Options, reporter: &mut R) -> Option<Finish> {
    let started = Instant::now();
    let job = job.clone().bounded();
    let limit = Duration::from_secs(job.max_seconds);
    let finish = |state, stopped_by, reason: Option<&str>, pages| {
        Some(Finish { state, stopped_by, reason: reason.map(str::to_string), seconds: started.elapsed().as_secs(), pages })
    };
    let guard = Guard::new(options.addresses.clone());
    let agent = options.user_agent.clone().unwrap_or_else(|| format!("Mozilla/5.0 (compatible; {})", crate::PRODUCT));
    let (Ok(url), Ok(client)) = (Url::parse(job.url.trim()), guard.http_client(&agent)) else {
        return finish(State::Refused, StoppedBy::Finished, Some("address"), 0);
    };
    let mut audit = Audit {
        options,
        reporter,
        guard,
        client,
        gate: Arc::new(Gate::new(Duration::from_secs(1))),
        robots: Robots::default(),
        browser: None,
        launches: 0,
        board: Board::new(job.max_problems, &job.skip),
        queue: Queue::default(),
        checker: None,
        started,
        limit,
        max_pages: job.max_pages,
        pages: 0,
        no_more_pages: false,
        error_pages: 0,
        seen_words: vec![],
    };
    // The last moments are for telling what is still held back.
    let look_until = started + limit.mul_f64(0.97).max(limit.saturating_sub(Duration::from_secs(4)));
    let ended = tokio::time::timeout_at(look_until.into(), audit.look(&url)).await;
    audit.checker = None;
    let out_of_time = ended.is_err();
    let ended = match ended {
        Ok(Err(end)) => Err(end),
        _ if out_of_time && audit.pages == 0 => Err(End::Nothing(State::Failed, "unreachable")),
        _ => audit.tell(true).await,
    };
    if let Some(browser) = audit.browser.take() {
        browser.close().await;
    }
    let pages = audit.pages;
    match ended {
        Err(End::Told) => None,
        Err(End::Full) => finish(State::Done, StoppedBy::Problems, None, pages),
        Err(End::Nothing(state, reason)) => {
            let by = if out_of_time { StoppedBy::Time } else { StoppedBy::Finished };
            finish(state, by, Some(reason), pages)
        }
        Err(End::Complete) => finish(State::Done, StoppedBy::Finished, None, pages),
        Ok(()) if out_of_time => finish(State::Done, StoppedBy::Time, None, pages),
        Ok(()) => finish(State::Done, StoppedBy::Finished, None, pages),
    }
}

/// A name that does not exist is a failure like any other; an address we must not visit is refused.
fn refused(refusal: Refusal) -> End {
    match refusal {
        Refusal::Unknown => End::Nothing(State::Failed, "unreachable"),
        _ => End::Nothing(State::Refused, "address"),
    }
}

/// The browser could not make a safe connection, and that is about the site's certificate.
fn is_certificate_error(code: &str) -> bool {
    code.starts_with("net::ERR_CERT_") && !code.contains("TRANSPARENCY") && !code.contains("UNABLE_TO_CHECK")
}

/// An address typed without http or https is tried over plain http too when there is nothing at https.
fn may_be_http_only(code: &str) -> bool {
    ["CONNECTION_REFUSED", "CONNECTION_RESET", "CONNECTION_CLOSED", "CONNECTION_TIMED_OUT", "SSL_", "ADDRESS_UNREACHABLE", "TIMED_OUT"]
        .iter()
        .any(|w| code.contains(w))
}

impl<R: Reporter> Audit<'_, R> {
    async fn look(&mut self, url: &Url) -> Step {
        // Before a browser is started or anything is sent.
        self.guard.check(url).await.map_err(refused)?;
        self.robots = self.read_robots(url).await;
        if !self.robots.allows(&path_of(url)) {
            return Err(End::Nothing(State::Refused, "robots"));
        }
        let first = self.first_page(url).await?;
        let site = Site::new(&first.url);
        if first.url.host_str() != url.host_str() {
            self.robots = self.read_robots(&first.url).await;
        }
        if let Some(delay) = self.robots.delay.filter(|d| *d > Duration::from_secs(1)) {
            self.gate = Arc::new(Gate::new(delay));
        }
        let print = fingerprint(&first.page.title, &first.page.text);
        self.queue.mark_seen(url);
        self.queue.mark_seen(&first.url);
        if !self.reporter.start(print.as_deref(), first.url.as_str(), &crate::text::cap(&clean(&first.page.title), 160)).await {
            return Err(End::Told);
        }
        self.checker = Some(Checker::start(self.client.clone(), self.gate.clone()));
        let home = first.url.clone();
        self.visit(&home, &site, Some(first)).await?;
        loop {
            self.broken_links(&site).await?;
            if self.pages >= self.max_pages || self.robots.closed {
                break;
            }
            let Some(link) = self.queue.next() else { break };
            if self.robots.allows(&path_of(&link.url)) {
                self.visit_link(link, &site).await?;
            }
        }
        self.no_more_pages = true;
        self.tell(true).await?;
        while !self.robots.closed {
            self.broken_links(&site).await?;
            let busy = self.checker.as_ref().is_some_and(Checker::is_busy);
            if !busy && self.checker.as_mut().is_none_or(|c| !c.wants_more() || self.queue.spare(0).map(|l| c.add(l)).is_none()) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        self.broken_links(&site).await
    }

    async fn read_robots(&self, url: &Url) -> Robots {
        let Ok(address) = url.join("/robots.txt") else { return Robots::default() };
        if self.guard.check(&address).await.is_err() {
            return Robots::default();
        }
        self.gate.pass().await;
        let Ok(mut answer) = self.client.get(address).send().await else { return Robots::default() };
        match answer.status().as_u16() {
            200 => {
                let mut text = Vec::new();
                while let Ok(Some(part)) = answer.chunk().await {
                    text.extend_from_slice(&part);
                    if text.len() > 500_000 {
                        break;
                    }
                }
                Robots::parse(&String::from_utf8_lossy(&text))
            }
            500..=599 => Robots::closed(),
            _ => Robots::default(),
        }
    }

    async fn open(&mut self, url: &Url, screen: Screen, site: Option<&Site>) -> Result<Load, OpenError> {
        self.gate.pass().await;
        let left = self.limit.saturating_sub(self.started.elapsed());
        let patience = Duration::from_secs(if site.is_some() { 30 } else { 45 }).min(left).max(Duration::from_secs(1));
        if self.browser.is_none() {
            self.launches += 1;
            let agent = self.options.user_agent.as_deref();
            match Browser::launch(&self.options.chrome, self.guard.clone(), agent).await {
                Ok(b) => self.browser = Some(b),
                Err(e) => {
                    tracing::error!("{e:#}");
                    return Err(OpenError::Browser(CdpError::Gone));
                }
            }
        }
        let Some(browser) = self.browser.as_mut() else { return Err(OpenError::Browser(CdpError::Gone)) };
        let result = browser.open(url, screen, site, patience).await;
        if let Err(e) = &result {
            tracing::debug!(error = %e, "a page did not open");
            if e.browser_is_gone() {
                if let Some(dead) = self.browser.take() {
                    dead.close().await;
                }
            }
        }
        result
    }

    /// The page the visitor gave us, or the reason why there is nothing to audit.
    async fn first_page(&mut self, url: &Url) -> Step<Load> {
        let mut url = url.clone();
        let mut tries = 0;
        loop {
            tries += 1;
            if !self.reporter.progress(0, &path_of(&url)).await {
                return Err(End::Told);
            }
            let why = match self.open(&url, Screen::Phone, None).await {
                Ok(load) => match unusable(&load) {
                    None => return Ok(load),
                    // Some pages draw themselves late; a second look decides.
                    Some(Unusable::Empty) if tries < 2 => continue,
                    Some(u) => return Err(End::Nothing(State::Failed, u.reason())),
                },
                Err(e) => e,
            };
            match why {
                OpenError::Refused(refusal) => return Err(refused(refusal)),
                OpenError::Net(code) if tries < 2 && !is_certificate_error(&code) => {
                    if url.scheme() == "https" && url.port().is_none() && may_be_http_only(&code) {
                        let _ = url.set_scheme("http");
                    }
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
                OpenError::Net(code) if is_certificate_error(&code) => {
                    if tries >= 2 {
                        return Err(self.bad_certificate(&url, code).await);
                    }
                }
                OpenError::NotAPage => return Err(End::Nothing(State::Failed, "empty")),
                OpenError::Browser(CdpError::Gone) if self.launches < 3 => {}
                OpenError::Browser(CdpError::Gone) => return Err(End::Nothing(State::Failed, "error")),
                _ => return Err(End::Nothing(State::Failed, "unreachable")),
            }
        }
    }

    /// Two visits were stopped by the certificate. No visitor gets past that, so it is the one problem to tell.
    async fn bad_certificate(&mut self, url: &Url, error: String) -> End {
        let certificate = match self.browser.as_mut() {
            Some(b) => b.certificate(url).await,
            None => None,
        };
        if !self.reporter.start(None, url.as_str(), "").await {
            return End::Told;
        }
        self.pages = 1;
        self.board.add(Sighting {
            check: "NET-006",
            key: "certificate".into(),
            severity: Severity::Critical,
            page: url.clone(),
            screen: Screen::Phone,
            element: None,
            weight: 1.0,
            detail: Detail::BadCertificate { error, certificate, now: judge::now() },
        });
        match self.tell(true).await {
            Err(end) => end,
            Ok(()) => End::Complete,
        }
    }

    async fn visit_link(&mut self, link: Link, site: &Site) -> Step {
        self.say_where(&link.url).await?;
        let Ok(load) = self.open(&link.url, Screen::Phone, Some(site)).await else { return Ok(()) };
        if is_broken(load.status) {
            return self.confirm_broken(link, load.status, site).await;
        }
        if unusable(&load).is_some() {
            // Too many visits for its taste, perhaps. It gets a rest.
            if matches!(load.status, 429 | 503) {
                tokio::time::sleep(Duration::from_secs(10)).await;
            }
            return Ok(());
        }
        let url = load.url.clone();
        self.queue.mark_seen(&url);
        self.visit(&url, site, Some(load)).await
    }

    async fn say_where(&mut self, url: &Url) -> Step {
        let path = crate::text::cap(&clean(&path_of(url)), 200);
        if self.reporter.progress(self.pages, &path).await {
            Ok(())
        } else {
            Err(End::Told)
        }
    }

    /// Looks at one page on a phone and on a computer. What both show is confirmed; what only one shows is looked at
    /// once more on the same screen.
    async fn visit(&mut self, url: &Url, site: &Site, phone: Option<Load>) -> Step {
        let phone = match phone {
            Some(load) => load,
            None => return Ok(()),
        };
        let home = self.pages == 0;
        self.pages += 1;
        self.take_links(&phone, site);
        let on_phone = judge::page(&phone, site, home);
        self.say_where(url).await?;
        let desktop = match self.open(url, Screen::Desktop, Some(site)).await {
            Ok(load) if unusable(&load).is_none() => load,
            _ => return self.tell(false).await,
        };
        self.take_links(&desktop, site);
        let on_desktop = judge::page(&desktop, site, home);
        self.confirm(&on_phone, &on_desktop).await;
        self.same_words(&phone, &desktop, site);
        self.tell(false).await?;
        for (screen, seen, other) in [(Screen::Desktop, &on_desktop, &on_phone), (Screen::Phone, &on_phone, &on_desktop)] {
            let open: Vec<Sighting> = seen
                .iter()
                .filter(|s| self.board.wants(s.check) && !self.board.has(s.check) && !holds(other, s))
                .cloned()
                .collect();
            if open.is_empty() {
                continue;
            }
            self.say_where(url).await?;
            if let Ok(again) = self.open(url, screen, Some(site)).await {
                if unusable(&again).is_none() {
                    self.confirm(&open, &judge::page(&again, site, home)).await;
                    self.tell(false).await?;
                }
            }
        }
        Ok(())
    }

    /// Puts what two loads agree on on the board. The second one is still open in the browser, for a picture.
    async fn confirm(&mut self, before: &[Sighting], now: &[Sighting]) {
        let mut fresh: Vec<&'static str> = Vec::new();
        for s in now {
            if !self.board.wants(s.check) {
                continue;
            }
            let Some(first) = before.iter().find(|b| b.check == s.check && b.key == s.key) else { continue };
            let mut agreed = s.clone();
            // Of two measurements of speed, the kinder one is told.
            if s.check.starts_with("PERF") && first.weight < s.weight {
                agreed.detail = first.detail.clone();
                agreed.weight = first.weight;
                agreed.screen = first.screen;
            }
            self.board.add(agreed);
            if !fresh.contains(&s.check) {
                fresh.push(s.check);
            }
        }
        let Some(page) = now.first().map(|s| s.page.clone()) else { return };
        for check in fresh {
            let Some(example) = self.board.needs_picture(check).filter(|s| s.page == page) else { continue };
            let edge = match example.detail {
                Detail::Wide { screen, page } => Some((screen, page)),
                _ => None,
            };
            let element = example.element.clone();
            if element.is_none() && check != "UX-011" {
                continue;
            }
            let picture = match &self.browser {
                Some(b) => b.picture(element.as_ref(), edge).await,
                None => None,
            };
            if let Some(picture) = picture {
                self.board.set_picture(check, picture);
            }
        }
    }

    /// The same title or description on two pages that are otherwise different.
    fn same_words(&mut self, phone: &Load, desktop: &Load, site: &Site) {
        let page = &desktop.page;
        // Pages of a list share a title for a good reason, and an address with a query is often one of those.
        if desktop.url.query().is_some() || !judge::is_for_search(desktop) || !site.has_page(&desktop.url) {
            return;
        }
        let description = |l: &Load| clean(l.page.description.as_deref().unwrap_or(""));
        let both = [
            ("SEO-004", clean(&page.title), clean(&phone.page.title)),
            ("SEO-005", description(desktop), description(phone)),
        ];
        let text = fingerprint("", &page.text);
        for (check, words, before) in both {
            if words.is_empty() || words != before {
                continue;
            }
            let me = SeenWords {
                check, words, page: desktop.url.clone(), screen: desktop.screen, canonical: page.canonical.clone(), text: text.clone(),
            };
            let twin = self.seen_words.iter().find(|o| {
                o.check == me.check && o.words == me.words && o.text.is_some() && me.text.is_some() && o.text != me.text
                    && (me.canonical.is_empty() || me.canonical != o.canonical)
            });
            if let Some(twin) = twin {
                for p in [twin, &me] {
                    let detail = if check == "SEO-004" { Detail::SameTitle(p.words.clone()) } else { Detail::SameDescription(p.words.clone()) };
                    self.board.add(Sighting {
                        check,
                        key: p.words.clone(),
                        severity: if check == "SEO-004" { Severity::Medium } else { Severity::Low },
                        page: p.page.clone(),
                        screen: p.screen,
                        element: None,
                        weight: 1.0,
                        detail,
                    });
                }
            }
            self.seen_words.push(me);
        }
    }

    fn take_links(&mut self, load: &Load, site: &Site) {
        for l in &load.page.links {
            let Ok(url) = Url::parse(&l.url) else { continue };
            if !site.has_page(&url) || !(l.shown || l.menu) || l.download || !self.robots.allows(&path_of(&url)) {
                continue;
            }
            self.queue.add(Link { url: normal(&url), text: l.text.clone(), from: load.url.to_string(), in_menu: l.menu });
        }
    }

    /// Hands links there is no room for to the checker, and looks in the browser at what it says is broken.
    async fn broken_links(&mut self, site: &Site) -> Step {
        if !self.board.wants("PRES-003") {
            return Ok(());
        }
        let room = if self.robots.closed { 0 } else { self.max_pages.saturating_sub(self.pages) };
        let mut broken = Vec::new();
        if let Some(checker) = self.checker.as_mut() {
            while !self.robots.closed && checker.wants_more() {
                let Some(link) = self.queue.spare(room) else { break };
                checker.add(link);
            }
            while let Some(b) = checker.next_broken() {
                broken.push(b);
            }
        }
        for (link, status) in broken {
            if self.error_pages < 6 {
                self.confirm_broken(link, status, site).await?;
            }
        }
        Ok(())
    }

    /// The server said it is not there; now the browser has to show a visitor the same.
    async fn confirm_broken(&mut self, link: Link, status: u16, site: &Site) -> Step {
        self.say_where(&link.url).await?;
        let Ok(load) = self.open(&link.url, Screen::Desktop, Some(site)).await else { return Ok(()) };
        if load.status != status || !shows_an_error_page(&load) || matches!(unusable(&load), Some(Unusable::Blocked)) {
            return Ok(());
        }
        self.error_pages += 1;
        let Ok(from) = Url::parse(&link.from) else { return Ok(()) };
        self.board.add(Sighting {
            check: "PRES-003",
            key: link.url.to_string(),
            severity: Severity::Medium,
            page: from,
            screen: Screen::Desktop,
            element: None,
            weight: f64::from(u8::from(link.in_menu)) + f64::from(u8::from(!link.text.is_empty())),
            detail: Detail::Link { url: link.url.clone(), status, text: link.text, in_menu: link.in_menu },
        });
        let is_example = self.board.needs_picture("PRES-003").is_some_and(|s| s.key == link.url.as_str());
        if let (true, Some(browser)) = (is_example, &self.browser) {
            if let Some(picture) = browser.picture(None, None).await {
                self.board.set_picture("PRES-003", picture);
            }
        }
        self.tell(false).await
    }

    /// Tells every problem whose time has come.
    async fn tell(&mut self, release: bool) -> Step {
        let part = self.started.elapsed().as_secs_f64() / self.limit.as_secs_f64();
        let release = release || may_release(self.pages, self.no_more_pages, part);
        while let Some(check) = self.board.next(release) {
            let Some((problem, picture)) = self.board.problem(check) else { break };
            let go_on = self.reporter.problem(&problem, picture.as_deref()).await;
            self.board.mark_told(check);
            if !go_on {
                return Err(End::Told);
            }
        }
        if self.board.is_full() {
            Err(End::Full)
        } else {
            Ok(())
        }
    }
}

fn holds(sightings: &[Sighting], s: &Sighting) -> bool {
    sightings.iter().any(|o| o.check == s.check && o.key == s.key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chrome_errors_are_told_apart() {
        assert!(is_certificate_error("net::ERR_CERT_DATE_INVALID") && is_certificate_error("net::ERR_CERT_COMMON_NAME_INVALID"));
        assert!(!is_certificate_error("net::ERR_CONNECTION_REFUSED"));
        assert!(may_be_http_only("net::ERR_CONNECTION_REFUSED") && may_be_http_only("net::ERR_SSL_PROTOCOL_ERROR"));
        assert!(!may_be_http_only("net::ERR_NAME_NOT_RESOLVED"));
    }
}
