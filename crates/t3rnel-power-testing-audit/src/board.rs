//! What has been confirmed, what was told already, and what to tell next.
//!
//! Critical and high problems go out at once. The rest waits until enough of the site has been seen to know which
//! of them are worth telling, because only a few can be told.

use crate::judge::{find_check, Sighting};
use crate::model::{Kind, Problem, Severity};
use std::collections::HashSet;

#[derive(Default)]
struct Entry {
    /// The first one is the example the problem is explained with.
    sightings: Vec<Sighting>,
    picture: Option<Vec<u8>>,
}

pub struct Board {
    max: usize,
    /// Checks that are done with: told in this audit or in an earlier run of it.
    closed: HashSet<String>,
    told: Vec<Kind>,
    held: Vec<(&'static str, Entry)>,
}

/// Enough is known after this many pages, or after this part of the time.
const PAGES_BEFORE_RELEASE: usize = 6;
const TIME_BEFORE_RELEASE: f64 = 0.6;

pub fn may_release(pages: usize, no_more_pages: bool, part_of_time: f64) -> bool {
    pages >= PAGES_BEFORE_RELEASE || no_more_pages || part_of_time >= TIME_BEFORE_RELEASE
}

impl Board {
    pub fn new(max: usize, skip: &[String]) -> Self {
        Self { max, closed: skip.iter().cloned().collect(), told: vec![], held: vec![] }
    }

    pub fn wants(&self, check: &str) -> bool {
        !self.closed.contains(check)
    }

    /// A confirmed example of this check is waiting to be told.
    pub fn has(&self, check: &str) -> bool {
        self.held.iter().any(|(c, _)| *c == check)
    }

    pub fn is_full(&self) -> bool {
        self.told.len() >= self.max
    }

    pub fn add(&mut self, sighting: Sighting) {
        if !self.wants(sighting.check) {
            return;
        }
        let i = match self.held.iter().position(|(c, _)| *c == sighting.check) {
            Some(i) => i,
            None => {
                self.held.push((sighting.check, Entry::default()));
                self.held.len() - 1
            }
        };
        let entry = &mut self.held[i].1;
        let known = entry.sightings.iter().any(|s| s.key == sighting.key && s.page == sighting.page);
        if known || entry.sightings.len() >= 200 {
            return;
        }
        // Once there is a picture of the example, the example stays.
        let better = entry.picture.is_none() && entry.sightings.first().is_some_and(|s| s.weight < sighting.weight);
        entry.sightings.insert(if better { 0 } else { entry.sightings.len() }, sighting);
    }

    /// The example that still needs a picture.
    pub fn needs_picture(&self, check: &str) -> Option<&Sighting> {
        let (_, entry) = self.held.iter().find(|(c, _)| *c == check)?;
        entry.sightings.first().filter(|_| entry.picture.is_none())
    }

    pub fn set_picture(&mut self, check: &str, picture: Vec<u8>) {
        if let Some((_, entry)) = self.held.iter_mut().find(|(c, _)| *c == check) {
            entry.picture = Some(picture);
        }
    }

    fn severity(entry: &Entry) -> Severity {
        entry.sightings.iter().map(|s| s.severity).max().unwrap_or(Severity::Low)
    }

    /// A problem of a kind that was told before has to be clearly more useful to come before one of a new kind.
    fn value(&self, check: &'static str, entry: &Entry) -> i32 {
        let info = find_check(check);
        let same_kind = self.told.iter().filter(|k| **k == info.kind).count() as i32;
        Self::severity(entry) as i32 * 10 + info.useful as i32 - 7 * same_kind
    }

    /// High ones do, but a third of the same kind waits with the rest, to leave room for something else. Critical
    /// ones never wait.
    fn goes_at_once(&self, check: &'static str, entry: &Entry) -> bool {
        let kind = find_check(check).kind;
        match Self::severity(entry) {
            Severity::Critical => true,
            Severity::High => self.told.iter().filter(|k| **k == kind).count() < 2,
            _ => false,
        }
    }

    /// The problem to tell now, or None when there is none or it is too early for those there are.
    pub fn next(&self, release: bool) -> Option<&'static str> {
        if self.is_full() {
            return None;
        }
        self.held
            .iter()
            .filter(|(c, e)| release || self.goes_at_once(c, e))
            // On a tie the one that was found first.
            .rev()
            .max_by_key(|(c, e)| self.value(c, e))
            .map(|(c, _)| *c)
    }

    pub fn problem(&self, check: &'static str) -> Option<(Problem, Option<Vec<u8>>)> {
        let (_, entry) = self.held.iter().find(|(c, _)| *c == check)?;
        let problem = crate::write::problem(check, Self::severity(entry), &entry.sightings);
        let picture = entry.picture.clone().filter(|_| !problem.sensitive);
        Some((problem.tidy(), picture))
    }

    pub fn mark_told(&mut self, check: &'static str) {
        self.held.retain(|(c, _)| *c != check);
        self.closed.insert(check.to_string());
        self.told.push(find_check(check).kind);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::facts::Screen;
    use crate::judge::Detail;
    use url::Url;

    fn seen(check: &'static str, severity: Severity, page: &str, weight: f64) -> Sighting {
        Sighting {
            check,
            key: format!("k{weight}"),
            severity,
            page: Url::parse("https://e.com/").unwrap().join(page).unwrap(),
            screen: Screen::Desktop,
            element: None,
            weight,
            detail: Detail::NoDescription,
        }
    }

    fn told_in_order(board: &mut Board, release: bool) -> Vec<&'static str> {
        std::iter::from_fn(|| {
            let c = board.next(release)?;
            board.mark_told(c);
            Some(c)
        })
        .collect()
    }

    #[test]
    fn high_goes_out_at_once_and_the_rest_waits() {
        let mut b = Board::new(5, &[]);
        b.add(seen("SEO-001", Severity::Low, "/", 1.0));
        b.add(seen("PRES-001", Severity::Medium, "/", 1.0));
        assert_eq!(b.next(false), None);
        b.add(seen("A11Y-003", Severity::High, "/", 1.0));
        assert_eq!(told_in_order(&mut b, false), ["A11Y-003"]);
        assert_eq!(told_in_order(&mut b, true), ["PRES-001", "SEO-001"]);
    }

    #[test]
    fn a_third_high_problem_of_one_kind_leaves_room_for_others() {
        let mut b = Board::new(5, &[]);
        for c in ["A11Y-002", "A11Y-003", "A11Y-011"] {
            b.add(seen(c, Severity::High, "/", 1.0));
        }
        assert_eq!(told_in_order(&mut b, false), ["A11Y-002", "A11Y-003"]);
        b.add(seen("SEC-001", Severity::Critical, "/", 1.0));
        assert_eq!(told_in_order(&mut b, false), ["SEC-001"]);
        assert_eq!(told_in_order(&mut b, true), ["A11Y-011"]);
    }

    #[test]
    fn it_is_time_to_release_after_six_pages_or_no_more_pages_or_most_of_the_time() {
        assert!(!may_release(5, false, 0.59));
        assert!(may_release(6, false, 0.1) && may_release(1, true, 0.1) && may_release(1, false, 0.6));
    }

    #[test]
    fn different_kinds_come_before_more_of_the_same() {
        let mut b = Board::new(3, &[]);
        for c in ["A11Y-001", "PERF-004", "PERF-001", "PERF-002", "UX-001"] {
            b.add(seen(c, Severity::Medium, "/", 1.0));
        }
        assert_eq!(told_in_order(&mut b, true), ["PERF-001", "UX-001", "A11Y-001"]);
    }

    #[test]
    fn never_more_than_the_maximum_and_never_what_was_told_before() {
        let mut b = Board::new(2, &["A11Y-001".into()]);
        for c in ["A11Y-001", "PRES-001", "PRES-003", "UX-001"] {
            b.add(seen(c, Severity::Medium, "/", 1.0));
        }
        let told = told_in_order(&mut b, true);
        assert_eq!(told.len(), 2);
        assert!(!told.contains(&"A11Y-001") && b.is_full());
        b.add(seen(told[0], Severity::Medium, "/other", 1.0));
        assert!(!b.wants(told[0]) && b.needs_picture(told[0]).is_none());
    }

    #[test]
    fn one_entry_for_a_kind_with_the_worst_example_first_until_it_has_a_picture() {
        let mut b = Board::new(5, &[]);
        b.add(seen("SEO-001", Severity::Low, "/a", 1.0));
        b.add(seen("SEO-001", Severity::Low, "/a", 1.0));
        b.add(seen("SEO-001", Severity::Low, "/b", 5.0));
        assert_eq!(b.needs_picture("SEO-001").unwrap().page.path(), "/b");
        b.set_picture("SEO-001", vec![1]);
        b.add(seen("SEO-001", Severity::Low, "/c", 9.0));
        let (p, picture) = b.problem("SEO-001").unwrap();
        assert_eq!((p.count, p.pages.len(), picture), (3, 3, Some(vec![1])));
        assert_eq!(p.page_url, "https://e.com/b");
    }
}
