//! robots.txt, read the way RFC 9309 says.

use std::time::Duration;

/// The name a site can use in robots.txt to speak to this program.
const OUR_NAME: &str = "t3pt-audit";

#[derive(Debug, Clone, Default)]
pub struct Robots {
    rules: Vec<Rule>,
    /// The file exists but the server failed to give it: only the page somebody asked for is opened.
    pub closed: bool,
    pub delay: Option<Duration>,
}

#[derive(Debug, Clone)]
struct Rule {
    allow: bool,
    path: String,
}

#[derive(Default)]
struct Group {
    names: Vec<String>,
    rules: Vec<Rule>,
    delay: Option<Duration>,
}

impl Robots {
    pub fn parse(text: &str) -> Self {
        let mut groups: Vec<Group> = Vec::new();
        let mut naming = false;
        for line in text.trim_start_matches('\u{feff}').lines().take(5000) {
            let line = line.split('#').next().unwrap_or("").trim();
            let Some((key, value)) = line.split_once(':') else { continue };
            let value = value.trim();
            match key.trim().to_ascii_lowercase().as_str() {
                "user-agent" => {
                    if !naming {
                        groups.push(Group::default());
                    }
                    naming = true;
                    if let Some(g) = groups.last_mut() {
                        g.names.push(value.to_ascii_lowercase());
                    }
                }
                key @ ("allow" | "disallow") => {
                    naming = false;
                    if let (Some(g), false) = (groups.last_mut(), value.is_empty()) {
                        g.rules.push(Rule { allow: key == "allow", path: value.to_string() });
                    }
                }
                "crawl-delay" => {
                    naming = false;
                    if let (Some(g), Ok(s)) = (groups.last_mut(), value.parse::<f64>()) {
                        g.delay = Some(Duration::from_secs_f64(s.clamp(0.0, 10.0)));
                    }
                }
                _ => {}
            }
        }
        // The groups that name us count together; when there is none, the groups for everybody do.
        let ours = groups.iter().any(|g| g.names.iter().any(|n| n == OUR_NAME));
        let name = if ours { OUR_NAME } else { "*" };
        let mut out = Self::default();
        for g in groups.into_iter().filter(|g| g.names.iter().any(|n| n == name)) {
            out.rules.extend(g.rules);
            out.delay = out.delay.max(g.delay);
        }
        out
    }

    pub fn closed() -> Self {
        Self { closed: true, ..Self::default() }
    }

    /// The longest rule that fits decides; between equals, "allow" does.
    pub fn allows(&self, path_and_query: &str) -> bool {
        self.rules
            .iter()
            .filter(|r| fits(&r.path, path_and_query))
            .max_by_key(|r| (r.path.len(), r.allow))
            .is_none_or(|r| r.allow)
    }
}

/// `*` stands for anything, `$` at the end for the end of the address.
fn fits(pattern: &str, path: &str) -> bool {
    let (pattern, to_the_end) = match pattern.strip_suffix('$') {
        Some(p) => (p, true),
        None => (pattern, false),
    };
    let mut parts = pattern.split('*');
    let Some(mut rest) = path.strip_prefix(parts.next().unwrap_or("")) else {
        return false;
    };
    let parts: Vec<&str> = parts.collect();
    for (i, part) in parts.iter().enumerate() {
        if to_the_end && i + 1 == parts.len() {
            return rest.ends_with(part);
        }
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }
    !to_the_end || rest.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_longest_rule_wins_and_allow_wins_a_tie() {
        let r = Robots::parse("User-agent: *\nDisallow: /shop\nAllow: /shop/open\nDisallow: /a\nAllow: /a\n");
        assert!(!r.allows("/shop/cart"));
        assert!(r.allows("/shop/open/1") && r.allows("/") && r.allows("/a"));
    }

    #[test]
    fn a_group_that_names_us_replaces_the_one_for_everybody() {
        let r = Robots::parse("User-agent: *\nDisallow: /\n\nUser-agent: other\nUser-agent: T3PT-Audit\nDisallow: /private # x\nCrawl-delay: 3");
        assert!(r.allows("/") && !r.allows("/private/x"));
        assert_eq!(r.delay, Some(Duration::from_secs(3)));
        assert!(!Robots::parse("User-agent: *\nDisallow: /").allows("/"));
    }

    #[test]
    fn stars_and_ends() {
        let r = Robots::parse("User-agent: *\nDisallow: /*.pdf$\nDisallow: /*?sort=\nDisallow:");
        assert!(!r.allows("/files/a.pdf") && r.allows("/files/a.pdf?x=1"));
        assert!(!r.allows("/list?sort=up") && r.allows("/list"));
        assert!(fits("/a$", "/a") && !fits("/a$", "/ab"));
    }

    #[test]
    fn no_file_or_nonsense_allows_everything() {
        assert!(Robots::default().allows("/x"));
        assert!(Robots::parse("<html>not found</html>").allows("/x"));
    }
}
