//! What belongs to the site under audit, and which of its pages to open next.

use std::collections::{HashMap, HashSet};
use url::Url;

/// The site is the host the first page ended up on, with or without `www.`. Other subdomains are often other
/// products, so their files count as the site's own but their pages are not opened.
#[derive(Debug, Clone)]
pub struct Site {
    base: String,
    port: Option<u16>,
}

fn bare_host(url: &Url) -> Option<String> {
    let host = url.host_str()?.trim_end_matches('.').to_ascii_lowercase();
    Some(host.strip_prefix("www.").map(str::to_string).unwrap_or(host))
}

impl Site {
    pub fn new(home: &Url) -> Self {
        Self { base: bare_host(home).unwrap_or_default(), port: home.port() }
    }

    /// A page of this site, which the audit may open.
    pub fn has_page(&self, url: &Url) -> bool {
        matches!(url.scheme(), "http" | "https")
            && url.port() == self.port
            && bare_host(url).as_deref() == Some(self.base.as_str())
    }

    pub fn is_same_host(&self, url: &Url) -> bool {
        bare_host(url).as_deref() == Some(self.base.as_str())
    }

    /// A file this site serves itself, also from one of its subdomains.
    pub fn owns(&self, url: &str) -> bool {
        Url::parse(url)
            .ok()
            .and_then(|u| bare_host(&u))
            .is_some_and(|h| h == self.base || h.ends_with(&format!(".{}", self.base)))
    }
}

/// One address for one page: no fragment, no advertising parameters.
pub fn normal(url: &Url) -> Url {
    let mut u = url.clone();
    u.set_fragment(None);
    let kept: Vec<(String, String)> = u
        .query_pairs()
        .filter(|(k, _)| !(k.starts_with("utm_") || matches!(k.as_ref(), "gclid" | "fbclid" | "msclkid" | "ref")))
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    if u.query().is_some() && kept.len() < u.query_pairs().count() {
        if kept.is_empty() {
            u.set_query(None);
        } else {
            u.query_pairs_mut().clear().extend_pairs(kept);
        }
    }
    u
}

pub fn path_of(url: &Url) -> String {
    match url.query() {
        Some(q) => format!("{}?{q}", url.path()),
        None => url.path().to_string(),
    }
}

/// `/shop` and `/shop/` are the same page to a visitor.
fn key(url: &Url) -> String {
    path_of(url).trim_end_matches('/').to_ascii_lowercase()
}

/// Opening these can change something, even with a plain link.
fn changes_something(url: &Url) -> bool {
    const WORDS: &[&str] = &[
        "logout", "log-out", "signout", "sign-out", "logoff", "delete", "remove", "unsubscribe", "add-to-cart",
        "add_to_cart", "addtocart", "add-to-wishlist", "wp-admin", "wp-login", "cdn-cgi", "action=", "vote", "checkout",
    ];
    let all = path_of(url).to_ascii_lowercase();
    WORDS.iter().any(|w| all.contains(w))
}

fn is_a_file(url: &Url) -> bool {
    const PAGES: &[&str] = &["html", "htm", "php", "asp", "aspx", "jsp", "shtml", "xhtml", "cfm"];
    let last = url.path().rsplit('/').next().unwrap_or("");
    match last.rsplit_once('.') {
        Some((_, ext)) => {
            let ext = ext.to_ascii_lowercase();
            (1..=5).contains(&ext.len())
                && ext.chars().all(|c| c.is_ascii_alphanumeric())
                && ext.chars().any(|c| c.is_ascii_alphabetic())
                && !PAGES.contains(&ext.as_str())
        }
        None => false,
    }
}

#[derive(Debug, Clone)]
pub struct Link {
    pub url: Url,
    /// What the visitor clicks on, and the page it is on.
    pub text: String,
    pub from: String,
    pub in_menu: bool,
}

/// The pages still to open. Pages people look at first come first, and no part of the site crowds out the rest.
#[derive(Default)]
pub struct Queue {
    waiting: Vec<(usize, Link)>,
    /// Files a page links to: never opened, but a link to them can be broken.
    files: Vec<Link>,
    seen: HashSet<String>,
    opened_per_part: HashMap<String, usize>,
    order: usize,
}

fn part(url: &Url) -> String {
    let mut segments = url.path().split('/').filter(|s| !s.is_empty());
    match (segments.next(), segments.next()) {
        (Some(first), Some(_)) => first.to_ascii_lowercase(),
        _ => String::new(),
    }
}

impl Queue {
    pub fn mark_seen(&mut self, url: &Url) {
        self.seen.insert(key(url));
    }

    /// True when this address had not been met before.
    pub fn add(&mut self, link: Link) -> bool {
        if !self.seen.insert(key(&link.url)) {
            return false;
        }
        self.order += 1;
        if changes_something(&link.url) {
            return true;
        }
        if is_a_file(&link.url) {
            self.files.push(link);
        } else {
            self.waiting.push((self.order, link));
        }
        true
    }

    fn cost(&self, order: usize, link: &Link) -> usize {
        const FIRST: &[&str] = &[
            "pric", "product", "shop", "store", "service", "contact", "about", "book", "menu", "order", "feature", "cart",
        ];
        let path = link.url.path().to_ascii_lowercase();
        let part = part(&link.url);
        let crowd = if part.is_empty() { 0 } else { self.opened_per_part.get(&part).copied().unwrap_or(0) };
        let depth = path.split('/').filter(|s| !s.is_empty()).count();
        order
            + crowd * 200
            + depth.saturating_sub(1) * 30
            + usize::from(link.url.query().is_some()) * 60
            + usize::from(!link.in_menu) * 40
            + usize::from(!FIRST.iter().any(|w| path.contains(w))) * 40
    }

    /// A link that will not be opened as a page, because there is no room for more than `keep`: only whether it works
    /// is still of interest.
    pub fn spare(&mut self, keep: usize) -> Option<Link> {
        if let Some(file) = self.files.pop() {
            return Some(file);
        }
        if self.waiting.len() <= keep {
            return None;
        }
        let last = (0..self.waiting.len()).max_by_key(|i| self.cost(self.waiting[*i].0, &self.waiting[*i].1))?;
        Some(self.waiting.swap_remove(last).1)
    }

    pub fn next(&mut self) -> Option<Link> {
        let best = (0..self.waiting.len()).min_by_key(|i| self.cost(self.waiting[*i].0, &self.waiting[*i].1))?;
        let (_, link) = self.waiting.swap_remove(best);
        *self.opened_per_part.entry(part(&link.url)).or_default() += 1;
        Some(link)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    fn link(s: &str) -> Link {
        Link { url: u(s), text: String::new(), from: String::new(), in_menu: false }
    }

    #[test]
    fn a_site_is_its_host_and_its_files_may_come_from_a_subdomain() {
        let site = Site::new(&u("https://www.example.co.zw/"));
        assert!(site.has_page(&u("https://example.co.zw/a")) && site.has_page(&u("http://www.example.co.zw/")));
        for other in ["https://shop.example.co.zw/", "https://notexample.co.zw/", "https://example.co.zw:8443/", "mailto:a@example.co.zw"] {
            assert!(!site.has_page(&u(other)), "{other}");
        }
        assert!(site.owns("https://static.example.co.zw/a.js"));
        assert!(!site.owns("https://evil-example.co.zw/a.js") && !site.owns("https://co.zw/a.js"));
    }

    #[test]
    fn the_same_page_is_opened_once() {
        let mut q = Queue::default();
        q.mark_seen(&u("https://e.com/"));
        assert!(!q.add(link("https://e.com")));
        assert!(q.add(link("https://e.com/About/")) && !q.add(link("https://www.e.com/about")));
        assert_eq!(normal(&u("https://e.com/a?utm_source=x&id=2#top")).as_str(), "https://e.com/a?id=2");
        assert_eq!(normal(&u("https://e.com/a?gclid=1")).as_str(), "https://e.com/a");
        assert_eq!(normal(&u("https://e.com/a?b")).as_str(), "https://e.com/a?b");
    }

    #[test]
    fn files_and_links_that_change_something_are_never_opened() {
        let mut q = Queue::default();
        for s in ["https://e.com/a.pdf", "https://e.com/logout", "https://e.com/?add-to-cart=5", "https://e.com/x.zip"] {
            q.add(link(s));
        }
        assert!(q.next().is_none());
        let files: Vec<_> = std::iter::from_fn(|| q.spare(9)).map(|l| l.url.path().to_string()).collect();
        assert_eq!(files, ["/x.zip", "/a.pdf"]);
        assert!(!is_a_file(&u("https://e.com/v1.2")) && !is_a_file(&u("https://e.com/index.php")));
    }

    #[test]
    fn important_pages_first_and_one_part_does_not_crowd_out_the_rest() {
        let mut q = Queue::default();
        for i in 0..5 {
            q.add(link(&format!("https://e.com/blog/post-{i}")));
        }
        q.add(link("https://e.com/pricing"));
        q.add(link("https://e.com/team/people"));
        let order: Vec<String> = std::iter::from_fn(|| q.next()).map(|l| l.url.path().to_string()).collect();
        assert_eq!(order[0], "/pricing");
        assert!(order.iter().position(|p| p == "/team/people").unwrap() <= 2, "{order:?}");
    }
}
