//! What goes in (a job) and what comes out (problems and how the audit ended).

use crate::text::{cap, clean, clean_block, mask_secrets};
use serde::{Deserialize, Serialize};
pub use t3rnel_power_testing_core::Severity;

#[derive(Debug, Clone, Deserialize)]
pub struct Job {
    #[serde(default)]
    pub job_id: String,
    pub url: String,
    pub max_problems: usize,
    pub max_seconds: u64,
    pub max_pages: usize,
    /// Checks already reported in an earlier run of the same audit.
    #[serde(default)]
    pub skip: Vec<String>,
}

impl Job {
    /// Whatever a job says, an audit stays between these limits.
    pub fn bounded(mut self) -> Self {
        self.max_problems = self.max_problems.clamp(1, 50);
        self.max_seconds = self.max_seconds.clamp(5, 3600);
        self.max_pages = self.max_pages.clamp(1, 100);
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Accessibility,
    Script,
    Network,
    Links,
    Layout,
    Speed,
    Search,
    Security,
    Content,
}

#[derive(Debug, Clone, Serialize)]
pub struct Problem {
    pub check_id: String,
    pub kind: Kind,
    pub severity: Severity,
    pub title: String,
    pub page_url: String,
    pub description: String,
    pub impact: String,
    pub evidence: String,
    pub steps: Vec<String>,
    pub fix: String,
    pub fix_code: Option<String>,
    pub count: usize,
    pub pages: Vec<String>,
    pub sensitive: bool,
}

pub const MAX_TITLE: usize = 160;
pub const MAX_TEXT: usize = 2000;
pub const MAX_STEPS: usize = 8;
pub const MAX_STEP: usize = 300;
pub const MAX_PAGES: usize = 10;

impl Problem {
    /// The last thing that happens to a problem before it leaves: page text in it is made harmless, key-like
    /// values are masked, and every part fits its limit.
    pub fn tidy(mut self) -> Self {
        let line = |s: &str, max| cap(&mask_secrets(&clean(s)), max);
        let block = |s: &str| cap(&mask_secrets(&clean_block(s)), MAX_TEXT);
        self.title = line(&self.title, MAX_TITLE);
        self.page_url = line(&self.page_url, MAX_TEXT);
        self.description = block(&self.description);
        self.impact = block(&self.impact);
        self.evidence = block(&self.evidence);
        self.fix = block(&self.fix);
        self.fix_code = self.fix_code.as_deref().map(block);
        self.steps = self.steps.iter().take(MAX_STEPS).map(|s| line(s, MAX_STEP)).collect();
        self.pages = self.pages.iter().take(MAX_PAGES).map(|s| line(s, MAX_TEXT)).collect();
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Done,
    Failed,
    Refused,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum StoppedBy {
    Problems,
    Time,
    Finished,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Finish {
    pub state: State,
    pub stopped_by: StoppedBy,
    /// Why there is no result: `blocked`, `unreachable`, `empty`, `robots`, `address` or `error`.
    pub reason: Option<String>,
    pub seconds: u64,
    pub pages: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_reads_the_contract_and_stays_within_limits() {
        let job: Job = serde_json::from_str(
            r#"{"schema_version":"3.0","job_id":"qa_1","url":"https://example.com/","max_problems":5,
                "max_seconds":999999,"max_pages":0,"skip":["A11Y-001"]}"#,
        )
        .unwrap();
        let job = job.bounded();
        assert_eq!((job.max_problems, job.max_seconds, job.max_pages), (5, 3600, 1));
        assert_eq!(job.skip, ["A11Y-001"]);
    }

    #[test]
    fn a_problem_leaves_within_the_limits_and_without_hidden_characters_or_keys() {
        let key = format!("sk_live_{}", "a1B2c3D4e5F6g7H8i9J0");
        let p = Problem {
            check_id: "X".into(),
            kind: Kind::Content,
            severity: Severity::Low,
            title: format!("evil\u{202e}title {}", "😀".repeat(200)),
            page_url: "https://example.com/".into(),
            description: "x".repeat(5000),
            impact: "a\u{0}b".into(),
            evidence: format!("line 1\nkey {key}"),
            steps: vec!["s".repeat(900); 20],
            fix: String::new(),
            fix_code: Some("y".repeat(3000)),
            count: 1,
            pages: vec!["p".into(); 30],
            sensitive: false,
        }
        .tidy();
        assert!(p.title.encode_utf16().count() <= MAX_TITLE && !p.title.contains('\u{202e}'));
        assert_eq!(p.description.chars().count(), MAX_TEXT);
        assert_eq!(p.impact, "a b");
        assert!(p.evidence.starts_with("line 1\nkey sk_live_") && !p.evidence.contains(&key));
        assert_eq!((p.steps.len(), p.pages.len()), (MAX_STEPS, MAX_PAGES));
        assert!(p.steps[0].chars().count() <= MAX_STEP && p.fix_code.unwrap().chars().count() <= MAX_TEXT);
    }
}
