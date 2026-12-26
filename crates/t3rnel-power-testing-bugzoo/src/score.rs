//! Scores what a tool or model reported about the Bug Zoo against the faults planted in it.

use crate::sut::bugzoo_answer_key;
use regex::RegexBuilder;
use serde::{Deserialize, Serialize};

/// One fault somebody reported, in their own words.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ReportedFault {
    pub title: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub details: String,
}

/// What was reported about the target with the faults, and about the one without.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Reported {
    pub defective: Vec<ReportedFault>,
    pub clean: Vec<ReportedFault>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Score {
    pub planted: usize,
    pub found: Vec<&'static str>,
    pub missed: Vec<&'static str>,
    /// Faults reported on the target that has none.
    pub false_alarms: usize,
    /// Share of the planted faults that were reported.
    pub recall: f64,
    /// Planted faults found, out of those and the false alarms together.
    pub precision: f64,
}

/// What a report must say to count for a fault: every pattern has to match its path, title or details.
fn wording(id: &str) -> &'static [&'static str] {
    const UNNAMED: &str = r"label|accessible name|no text|unnamed|screen reader";
    const SAYS_TITLE: &str =
        r"<title>|title (element|tag|is empty)|(page|document) title|(empty|missing|blank|no)\W.{0,20}\btitle";
    match id {
        "BZ-01" => &[r"\balt\b|alternative text"],
        "BZ-02" => &[r"search|input", UNNAMED],
        "BZ-03" => &[r"cart|button", UNNAMED],
        "BZ-04" => &[r"lorem|filler|dummy text|placeholder (text|copy|content|description)"],
        "BZ-05" => &[r"\brtl\b|right.to.left|\bdir\b|text direction"],
        "BZ-06" => &[r"content.security.policy|\bcsp\b|x-content-type-options|nosniff"],
        "BZ-07" => &[r"admin/metrics", r"auth|anonymous|public|without (a |any )?(token|credential|sign|log)"],
        "BZ-08" => &[r"boom", r"stack|trace|internal|leak|debug"],
        "BZ-09" => &[r"callback", r"token", r"url|query|address|link|parameter|leak|expos"],
        "BZ-10" => &[r"x-frame-options|frame-ancestors|clickjack"],
        "BZ-11" => &[r"/admin", r"\blang\b|language (attribute|of the page)"],
        "BZ-12" => &[r"/admin", SAYS_TITLE],
        _ => &[],
    }
}

fn describes(fault: &ReportedFault, id: &str) -> bool {
    let text = format!("{}\n{}\n{}", fault.path, fault.title, fault.details);
    let patterns = wording(id);
    !patterns.is_empty()
        && patterns.iter().all(|p| {
            RegexBuilder::new(p).case_insensitive(true).build().is_ok_and(|r| r.is_match(&text))
        })
}

pub fn score(reported: &Reported) -> Score {
    let (found, missed): (Vec<_>, Vec<_>) = bugzoo_answer_key()
        .into_iter()
        .map(|d| d.id)
        .partition(|id| reported.defective.iter().any(|f| describes(f, id)));
    let planted = found.len() + missed.len();
    let false_alarms = reported.clean.len();
    let claimed = found.len() + false_alarms;
    Score {
        planted,
        false_alarms,
        recall: found.len() as f64 / planted as f64,
        precision: if claimed == 0 { 0.0 } else { found.len() as f64 / claimed as f64 },
        found,
        missed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fault(path: &str, title: &str) -> ReportedFault {
        ReportedFault { path: path.into(), title: title.into(), details: String::new() }
    }

    #[test]
    fn the_answer_key_itself_finds_every_fault() {
        let defective = bugzoo_answer_key().iter().map(|d| fault("/", d.summary)).collect();
        let s = score(&Reported { defective, clean: vec![] });
        assert_eq!((s.missed, s.recall, s.precision), (vec![], 1.0, 1.0));
    }

    #[test]
    fn a_report_counts_only_for_the_fault_it_describes() {
        let cases = [
            (fault("/", "The search box has no label, only a placeholder"), vec!["BZ-02"]),
            (fault("/", "Icon button for the cart has no accessible name"), vec!["BZ-03"]),
            (fault("/admin", "Page title is empty"), vec!["BZ-12"]),
            (fault("/", "Page title is short"), vec![]),
            (fault("/api/admin/metrics", "Metrics are readable without authentication"), vec!["BZ-07"]),
            (fault("/api/boom", "Returns a 500"), vec![]),
            (fault("/", "No CSP and no X-Frame-Options header"), vec!["BZ-06", "BZ-10"]),
        ];
        for (reported, expected) in cases {
            let title = reported.title.clone();
            assert_eq!(score(&Reported { defective: vec![reported], clean: vec![] }).found, expected, "{title}");
        }
    }

    #[test]
    fn a_fault_reported_on_the_clean_target_costs_precision() {
        let s = score(&Reported {
            defective: vec![fault("/", "Lorem ipsum in the description")],
            clean: vec![fault("/", "The colours are dull")],
        });
        assert_eq!((s.found.len(), s.false_alarms, s.precision), (1, 1, 0.5));
        assert_eq!(score(&Reported::default()).precision, 0.0);
    }
}
