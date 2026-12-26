//! Askama template bindings for HTML and Markdown run reports.

use askama::Template;
use crate::{ClaimRollup, Report, ReportFinding, ReportSummary};

pub struct GateView {
    pub present: bool,
    pub passed: bool,
    pub reasons: Vec<String>,
}

impl GateView {
    fn from_opt(gate: Option<&crate::GateSummary>) -> Self {
        match gate {
            Some(g) => Self {
                present: true,
                passed: g.passed,
                reasons: g.reasons.clone(),
            },
            None => Self {
                present: false,
                passed: false,
                reasons: vec![],
            },
        }
    }
}

#[derive(Template)]
#[template(path = "report.html")]
pub struct HtmlReport<'a> {
    pub run_name: &'a str,
    pub run_id: String,
    pub run_state: &'a str,
    pub verdict: &'a str,
    pub cycles: u32,
    pub generated_at: String,
    pub summary: &'a ReportSummary,
    pub severity_rows: Vec<String>,
    pub coverage_pct: String,
    pub claims: &'a ClaimRollup,
    pub gate: GateView,
    pub findings: Vec<HtmlFinding<'a>>,
}

pub struct HtmlFinding<'a> {
    pub title: &'a str,
    pub description: &'a str,
    pub severity: &'a str,
    pub status: &'a str,
    pub source: &'a str,
    pub module: String,
    pub owner_hint: String,
    pub repro: &'a [String],
    pub judge_line: String,
}

fn finding_view(f: &ReportFinding) -> (String, String, String) {
    (
        f.module.clone().unwrap_or_default(),
        f.owner_hint.clone().unwrap_or_default(),
        match f.judge_reproduced {
            Some(true) => "yes".into(),
            Some(false) => "no".into(),
            None => String::new(),
        },
    )
}

impl<'a> From<&'a Report> for HtmlReport<'a> {
    fn from(r: &'a Report) -> Self {
        Self {
            run_name: &r.run_name,
            run_id: r.run_id.to_string(),
            run_state: &r.run_state,
            verdict: &r.verdict,
            cycles: r.cycles,
            generated_at: r.generated_at.format("%Y-%m-%d %H:%M UTC").to_string(),
            summary: &r.summary,
            severity_rows: r
                .summary
                .by_severity
                .iter()
                .map(|(k, v)| format!("{}: {}", k, v))
                .collect(),
            coverage_pct: format!("{:.1}", r.claims.coverage * 100.0),
            claims: &r.claims,
            gate: GateView::from_opt(r.gate.as_ref()),
            findings: r.findings.iter().map(HtmlFinding::from).collect(),
        }
    }
}

impl<'a> From<&'a ReportFinding> for HtmlFinding<'a> {
    fn from(f: &'a ReportFinding) -> Self {
        let (module, owner_hint, judge_line) = finding_view(f);
        Self {
            title: &f.title,
            description: &f.description,
            severity: &f.severity,
            status: &f.status,
            source: &f.source,
            module,
            owner_hint,
            repro: &f.repro,
            judge_line,
        }
    }
}

#[derive(Template)]
#[template(path = "report.md")]
pub struct MdReport<'a> {
    pub run_name: &'a str,
    pub run_id: String,
    pub run_state: &'a str,
    pub verdict: &'a str,
    pub cycles: u32,
    pub generated_at: String,
    pub summary: &'a ReportSummary,
    pub severity_rows: Vec<String>,
    pub coverage_pct: String,
    pub claims: &'a ClaimRollup,
    pub gate: GateView,
    pub findings: Vec<MdFinding<'a>>,
}

pub struct MdFinding<'a> {
    pub title: &'a str,
    pub description: &'a str,
    pub severity: &'a str,
    pub status: &'a str,
    pub source: &'a str,
    pub module: String,
    pub owner_hint: String,
    pub repro: &'a [String],
    pub judge_line: String,
}

impl<'a> From<&'a Report> for MdReport<'a> {
    fn from(r: &'a Report) -> Self {
        Self {
            run_name: &r.run_name,
            run_id: r.run_id.to_string(),
            run_state: &r.run_state,
            verdict: &r.verdict,
            cycles: r.cycles,
            generated_at: r.generated_at.format("%Y-%m-%d %H:%M UTC").to_string(),
            summary: &r.summary,
            severity_rows: r
                .summary
                .by_severity
                .iter()
                .map(|(k, v)| format!("{}: {}", k, v))
                .collect(),
            coverage_pct: format!("{:.1}", r.claims.coverage * 100.0),
            claims: &r.claims,
            gate: GateView::from_opt(r.gate.as_ref()),
            findings: r.findings.iter().map(MdFinding::from).collect(),
        }
    }
}

impl<'a> From<&'a ReportFinding> for MdFinding<'a> {
    fn from(f: &'a ReportFinding) -> Self {
        let (module, owner_hint, judge_line) = finding_view(f);
        Self {
            title: &f.title,
            description: &f.description,
            severity: &f.severity,
            status: &f.status,
            source: &f.source,
            module,
            owner_hint,
            repro: &f.repro,
            judge_line,
        }
    }
}
