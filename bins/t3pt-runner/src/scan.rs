//! Scans a checked-out repository with the open-source scanners installed next to the runner.

use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;
use t3rnel_power_testing_core::{EnvironmentTag, Severity};
use t3rnel_power_testing_drivers::{run_scanner, ScannerFinding, ScannerKind, ScannerRequest};
use tracing::{info, warn};

/// Known vulnerable packages and unsafe configuration, leaked secrets, and unsafe code.
const SCANNERS: [ScannerKind; 3] = [ScannerKind::Trivy, ScannerKind::Gitleaks, ScannerKind::Semgrep];
const SCANNER_LIMIT_SECS: u64 = 1200;
/// The service takes 1 MB, and sealing adds a third.
const REPORT_LIMIT_BYTES: usize = 700_000;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Counts {
    pub critical: usize,
    pub high: usize,
    pub medium: usize,
    pub low: usize,
}

/// All that the service can read about a scan.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Summary {
    pub findings: Counts,
    /// Findings proved by a second look. Scanners alone prove none.
    pub confirmed: usize,
    pub tools: Vec<String>,
}

impl Summary {
    pub fn has_at_least(&self, level: Severity) -> bool {
        let f = &self.findings;
        [(Severity::Critical, f.critical), (Severity::High, f.high), (Severity::Medium, f.medium), (Severity::Low, f.low)]
            .iter()
            .any(|(severity, n)| *severity >= level && *n > 0)
    }
}

/// What the customer reads after opening the sealed result.
#[derive(Debug, Serialize, Deserialize)]
pub struct Report {
    pub repository: String,
    pub commit: String,
    pub summary: Summary,
    pub findings: Vec<ScannerFinding>,
    /// Findings left out because the report would be too large, the least severe first.
    pub left_out: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl Report {
    pub fn failed(repository: &str, commit: &str, error: String) -> Self {
        Self {
            repository: repository.into(),
            commit: commit.into(),
            summary: Summary::default(),
            findings: Vec::new(),
            left_out: 0,
            error: Some(error),
        }
    }

    pub fn to_bytes(&mut self) -> Result<Vec<u8>> {
        loop {
            let bytes = serde_json::to_vec(self)?;
            if bytes.len() <= REPORT_LIMIT_BYTES || self.findings.is_empty() {
                return Ok(bytes);
            }
            let keep = self.findings.len() * REPORT_LIMIT_BYTES / bytes.len() * 9 / 10;
            self.left_out += self.findings.len() - keep;
            self.findings.truncate(keep);
        }
    }
}

pub async fn scan(dir: &Path, repository: &str, commit: &str) -> Result<Report> {
    let dir = dir.canonicalize()?;
    let mut summary = Summary::default();
    let mut findings = Vec::new();
    for kind in SCANNERS {
        let meta = kind.meta();
        if which::which(meta.binary).is_err() {
            warn!("{} is not installed, so this scan runs without it", meta.id);
            continue;
        }
        let done = run_scanner(&ScannerRequest {
            kind,
            target: dir.to_string_lossy().into_owned(),
            environment: EnvironmentTag::Local,
            hostile_authorized: false,
            timeout_secs: Some(SCANNER_LIMIT_SECS),
        })
        .await
        .map_err(|e| anyhow!(e))?;
        info!("{}: {} findings in {} s", meta.id, done.findings.len(), done.duration_ms / 1000);
        summary.tools.push(meta.id.into());
        findings.extend(done.findings);
    }
    if summary.tools.is_empty() {
        bail!("no scanner is installed: install trivy, gitleaks or semgrep, or use the container image");
    }

    let root = format!("{}/", dir.display());
    for f in &mut findings {
        f.raw = serde_json::Value::Null;
        f.location = f.location.take().map(|l| l.trim_start_matches("file://").replace(&root, ""));
        *match f.severity {
            Severity::Critical => &mut summary.findings.critical,
            Severity::High => &mut summary.findings.high,
            Severity::Medium => &mut summary.findings.medium,
            Severity::Low => &mut summary.findings.low,
        } += 1;
    }
    findings.sort_by_key(|f| std::cmp::Reverse(f.severity));
    Ok(Report { repository: repository.into(), commit: commit.into(), summary, findings, left_out: 0, error: None })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finding(severity: Severity) -> ScannerFinding {
        ScannerFinding {
            tool: "t".into(),
            rule_id: "r".into(),
            title: "x".repeat(1000),
            message: String::new(),
            severity,
            location: None,
            line: None,
            cwe_ids: vec![],
            owasp_tags: vec![],
            fingerprint: None,
            raw: serde_json::Value::Null,
        }
    }

    #[test]
    fn a_report_that_is_too_large_loses_its_least_severe_findings_and_says_how_many() {
        let mut report = Report::failed("r", "c", String::new());
        report.findings = (0..2000).map(|i| finding(if i < 10 { Severity::Critical } else { Severity::Low })).collect();
        let bytes = report.to_bytes().unwrap();
        assert!(bytes.len() <= REPORT_LIMIT_BYTES);
        let read: Report = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(read.findings.len() + read.left_out, 2000);
        assert_eq!(read.findings.iter().filter(|f| f.severity == Severity::Critical).count(), 10);
    }

    #[test]
    fn a_level_covers_everything_above_it() {
        let summary = Summary { findings: Counts { high: 1, ..Counts::default() }, ..Summary::default() };
        assert!(summary.has_at_least(Severity::High) && summary.has_at_least(Severity::Low));
        assert!(!summary.has_at_least(Severity::Critical));
    }
}
