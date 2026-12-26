//! Command-line specifications and native-JSON normalizers for all 18 open-source security,
//! supply-chain, TLS, accessibility, and performance scanners.

use crate::scanners::sarif::ScannerFinding;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;
use t3rnel_power_testing_core::{ActionClass, Severity};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ScannerKind {
    Trivy,
    Grype,
    Semgrep,
    Gitleaks,
    Trufflehog,
    Nuclei,
    Nikto,
    Sqlmap,
    Ffuf,
    Nmap,
    Zap,
    Testssl,
    Shcheck,
    K6,
    Lighthouse,
    Pa11y,
    Checkov,
    OsvScanner,
}

#[derive(Debug, Clone, Copy)]
pub struct ScannerMeta {
    pub kind: ScannerKind,
    pub id: &'static str,
    pub binary: &'static str,
    pub alt_binary: Option<&'static str>,
    pub action_class: ActionClass,
    pub category: &'static str,
    pub default_timeout_secs: u64,
    pub supports_sarif: bool,
}

impl ScannerKind {
    pub fn all() -> &'static [ScannerKind] {
        &[
            Self::Trivy,
            Self::Grype,
            Self::Semgrep,
            Self::Gitleaks,
            Self::Trufflehog,
            Self::Nuclei,
            Self::Nikto,
            Self::Sqlmap,
            Self::Ffuf,
            Self::Nmap,
            Self::Zap,
            Self::Testssl,
            Self::Shcheck,
            Self::K6,
            Self::Lighthouse,
            Self::Pa11y,
            Self::Checkov,
            Self::OsvScanner,
        ]
    }

    pub fn parse(s: &str) -> Option<Self> {
        let low = s.trim().to_ascii_lowercase().replace('_', "-");
        Self::all()
            .iter()
            .copied()
            .find(|k| k.meta().id == low || k.meta().binary == low)
    }

    pub fn meta(&self) -> ScannerMeta {
        match self {
            Self::Trivy => ScannerMeta {
                kind: *self,
                id: "trivy",
                binary: "trivy",
                alt_binary: None,
                action_class: ActionClass::Read,
                category: "sca-iac-container",
                default_timeout_secs: 180,
                supports_sarif: true,
            },
            Self::Grype => ScannerMeta {
                kind: *self,
                id: "grype",
                binary: "grype",
                alt_binary: None,
                action_class: ActionClass::Read,
                category: "sca-container",
                default_timeout_secs: 180,
                supports_sarif: true,
            },
            Self::Semgrep => ScannerMeta {
                kind: *self,
                id: "semgrep",
                binary: "semgrep",
                alt_binary: None,
                action_class: ActionClass::Read,
                category: "sast",
                default_timeout_secs: 240,
                supports_sarif: true,
            },
            Self::Gitleaks => ScannerMeta {
                kind: *self,
                id: "gitleaks",
                binary: "gitleaks",
                alt_binary: None,
                action_class: ActionClass::Read,
                category: "secrets",
                default_timeout_secs: 120,
                supports_sarif: true,
            },
            Self::Trufflehog => ScannerMeta {
                kind: *self,
                id: "trufflehog",
                binary: "trufflehog",
                alt_binary: None,
                action_class: ActionClass::Read,
                category: "secrets",
                default_timeout_secs: 180,
                supports_sarif: false,
            },
            Self::Nuclei => ScannerMeta {
                kind: *self,
                id: "nuclei",
                binary: "nuclei",
                alt_binary: None,
                action_class: ActionClass::Hostile,
                category: "dast-templates",
                default_timeout_secs: 300,
                supports_sarif: true,
            },
            Self::Nikto => ScannerMeta {
                kind: *self,
                id: "nikto",
                binary: "nikto",
                alt_binary: Some("nikto.pl"),
                action_class: ActionClass::Hostile,
                category: "dast-web",
                default_timeout_secs: 240,
                supports_sarif: false,
            },
            Self::Sqlmap => ScannerMeta {
                kind: *self,
                id: "sqlmap",
                binary: "sqlmap",
                alt_binary: None,
                action_class: ActionClass::Hostile,
                category: "dast-sqli",
                default_timeout_secs: 240,
                supports_sarif: false,
            },
            Self::Ffuf => ScannerMeta {
                kind: *self,
                id: "ffuf",
                binary: "ffuf",
                alt_binary: None,
                action_class: ActionClass::Hostile,
                category: "dast-fuzz",
                default_timeout_secs: 180,
                supports_sarif: false,
            },
            Self::Nmap => ScannerMeta {
                kind: *self,
                id: "nmap",
                binary: "nmap",
                alt_binary: None,
                action_class: ActionClass::Hostile,
                category: "network-ports",
                default_timeout_secs: 180,
                supports_sarif: false,
            },
            Self::Zap => ScannerMeta {
                kind: *self,
                id: "zap",
                binary: "zap-baseline.py",
                alt_binary: Some("zap.sh"),
                action_class: ActionClass::Hostile,
                category: "dast-proxy",
                default_timeout_secs: 360,
                supports_sarif: false,
            },
            Self::Testssl => ScannerMeta {
                kind: *self,
                id: "testssl",
                binary: "testssl.sh",
                alt_binary: Some("testssl"),
                action_class: ActionClass::Read,
                category: "tls",
                default_timeout_secs: 180,
                supports_sarif: false,
            },
            Self::Shcheck => ScannerMeta {
                kind: *self,
                id: "shcheck",
                binary: "shcheck.py",
                alt_binary: Some("shcheck"),
                action_class: ActionClass::Read,
                category: "http-headers",
                default_timeout_secs: 60,
                supports_sarif: false,
            },
            Self::K6 => ScannerMeta {
                kind: *self,
                id: "k6",
                binary: "k6",
                alt_binary: None,
                action_class: ActionClass::Write,
                category: "load-perf",
                default_timeout_secs: 300,
                supports_sarif: false,
            },
            Self::Lighthouse => ScannerMeta {
                kind: *self,
                id: "lighthouse",
                binary: "lighthouse",
                alt_binary: None,
                action_class: ActionClass::Read,
                category: "perf-web-vitals",
                default_timeout_secs: 180,
                supports_sarif: false,
            },
            Self::Pa11y => ScannerMeta {
                kind: *self,
                id: "pa11y",
                binary: "pa11y",
                alt_binary: None,
                action_class: ActionClass::Read,
                category: "accessibility",
                default_timeout_secs: 120,
                supports_sarif: false,
            },
            Self::Checkov => ScannerMeta {
                kind: *self,
                id: "checkov",
                binary: "checkov",
                alt_binary: None,
                action_class: ActionClass::Read,
                category: "iac",
                default_timeout_secs: 180,
                supports_sarif: true,
            },
            Self::OsvScanner => ScannerMeta {
                kind: *self,
                id: "osv-scanner",
                binary: "osv-scanner",
                alt_binary: None,
                action_class: ActionClass::Read,
                category: "sca-osv",
                default_timeout_secs: 180,
                supports_sarif: true,
            },
        }
    }
}

pub fn scanner_registry() -> Vec<ScannerMeta> {
    ScannerKind::all().iter().map(ScannerKind::meta).collect()
}

pub fn validate_target_arg(target: &str) -> Result<String, String> {
    let t = target.trim();
    if t.is_empty() {
        return Err("scanner target must not be empty".into());
    }
    if t.starts_with('-') {
        return Err("scanner target must not start with '-' (flag injection refused)".into());
    }
    if t.chars().any(|c| {
        c.is_control() || matches!(c, ';' | '&' | '|' | '`' | '$' | '>' | '<' | '\n' | '\r' | '\0')
    }) {
        return Err("scanner target contains disallowed shell/control characters".into());
    }
    Ok(t.to_string())
}

/// Constructs safe, non-shell `(program, args)` for each scanner adapter.
pub fn build_scanner_command(
    kind: ScannerKind,
    target: &str,
    out_file: &Path,
    out_dir: &Path,
) -> Result<(String, Vec<String>), String> {
    let clean_target = validate_target_arg(target)?;
    let out_str = out_file.to_string_lossy().into_owned();
    let dir_str = out_dir.to_string_lossy().into_owned();
    let meta = kind.meta();

    let args = match kind {
        ScannerKind::Trivy => vec![
            "fs".into(),
            // Gitleaks looks for secrets, and hides them.
            "--scanners".into(),
            "vuln,misconfig".into(),
            // Its own limit of 5 minutes ends the first download of the database on a slow connection;
            // `run_scanner` has the limit that counts.
            "--timeout".into(),
            "60m".into(),
            "--format".into(),
            "sarif".into(),
            "--output".into(),
            out_str,
            clean_target,
        ],
        ScannerKind::Grype => vec![
            clean_target,
            "-o".into(),
            "sarif".into(),
            "--file".into(),
            out_str,
        ],
        ScannerKind::Semgrep => vec![
            "scan".into(),
            "--config".into(),
            "p/default".into(),
            "--metrics".into(),
            "off".into(),
            "--sarif".into(),
            "--output".into(),
            out_str,
            clean_target,
        ],
        ScannerKind::Gitleaks => vec![
            "detect".into(),
            "--source".into(),
            clean_target,
            "--report-format".into(),
            "sarif".into(),
            "--report-path".into(),
            out_str,
            "--no-git".into(),
            // The report must not repeat the secret it found.
            "--redact".into(),
        ],
        ScannerKind::Trufflehog => vec![
            "filesystem".into(),
            clean_target,
            "--json".into(),
        ],
        ScannerKind::Nuclei => vec![
            "-u".into(),
            clean_target,
            "-sarif".into(),
            "-o".into(),
            out_str,
            "-silent".into(),
        ],
        ScannerKind::Nikto => vec![
            "-h".into(),
            clean_target,
            "-Format".into(),
            "json".into(),
            "-o".into(),
            out_str,
        ],
        ScannerKind::Sqlmap => vec![
            "-u".into(),
            clean_target,
            "--batch".into(),
            "--level".into(),
            "1".into(),
            "--risk".into(),
            "1".into(),
            "--output-dir".into(),
            dir_str,
        ],
        ScannerKind::Ffuf => {
            let fuzz_url = if clean_target.contains("FUZZ") {
                clean_target
            } else {
                format!("{}/FUZZ", clean_target.trim_end_matches('/'))
            };
            vec![
                "-u".into(),
                fuzz_url,
                "-of".into(),
                "json".into(),
                "-o".into(),
                out_str,
            ]
        }
        ScannerKind::Nmap => vec![
            "-sV".into(),
            "-Pn".into(),
            "-oX".into(),
            out_str,
            clean_target,
        ],
        ScannerKind::Zap => vec![
            "-t".into(),
            clean_target,
            "-J".into(),
            out_str,
        ],
        ScannerKind::Testssl => vec![
            "--jsonfile".into(),
            out_str,
            "--quiet".into(),
            clean_target,
        ],
        ScannerKind::Shcheck => vec![
            "-j".into(),
            "-d".into(),
            clean_target,
        ],
        ScannerKind::K6 => vec![
            "run".into(),
            "--summary-export".into(),
            out_str,
            clean_target,
        ],
        ScannerKind::Lighthouse => vec![
            clean_target,
            "--output=json".into(),
            format!("--output-path={out_str}"),
            "--chrome-flags=--headless --no-sandbox".into(),
            "--quiet".into(),
        ],
        ScannerKind::Pa11y => vec![
            "--reporter".into(),
            "json".into(),
            clean_target,
        ],
        ScannerKind::Checkov => vec![
            "-d".into(),
            clean_target,
            "-o".into(),
            "sarif".into(),
            "--output-file-path".into(),
            dir_str,
        ],
        ScannerKind::OsvScanner => vec![
            "scan".into(),
            "--format".into(),
            "sarif".into(),
            "--output".into(),
            out_str,
            clean_target,
        ],
    };

    Ok((meta.binary.to_string(), args))
}

/// Normalizes native JSON/text outputs from tools that do not emit SARIF 2.1.0 natively.
pub fn parse_native_output(kind: ScannerKind, raw: &str, target: &str) -> Vec<ScannerFinding> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let id = kind.meta().id.to_string();

    match kind {
        ScannerKind::Trufflehog => trimmed
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .map(|v| {
                let det = v
                    .get("DetectorName")
                    .and_then(|x| x.as_str())
                    .unwrap_or("secret")
                    .to_string();
                let verified = v.get("Verified").and_then(|x| x.as_bool()).unwrap_or(false);
                ScannerFinding {
                    tool: id.clone(),
                    rule_id: format!("trufflehog.{det}"),
                    title: format!("Exposed {det} credential"),
                    message: format!("TruffleHog detected {det} (verified={verified})"),
                    severity: if verified { Severity::Critical } else { Severity::High },
                    location: v
                        .pointer("/SourceMetadata/Data/Filesystem/file")
                        .and_then(|x| x.as_str())
                        .map(String::from),
                    line: v
                        .pointer("/SourceMetadata/Data/Filesystem/line")
                        .and_then(|x| x.as_u64())
                        .map(|n| n as u32),
                    cwe_ids: vec!["CWE-798".into()],
                    owasp_tags: vec!["OWASP-A07:2021".into()],
                    fingerprint: None,
                    raw: v,
                }
            })
            .collect(),
        ScannerKind::Pa11y => serde_json::from_str::<Vec<Value>>(trimmed)
            .unwrap_or_default()
            .into_iter()
            .filter(|v| v.get("type").and_then(|t| t.as_str()) == Some("error"))
            .map(|v| ScannerFinding {
                tool: id.clone(),
                rule_id: v
                    .get("code")
                    .and_then(|c| c.as_str())
                    .unwrap_or("wcag-error")
                    .to_string(),
                title: "WCAG accessibility violation".into(),
                message: v
                    .get("message")
                    .and_then(|m| m.as_str())
                    .unwrap_or("Accessibility error")
                    .to_string(),
                severity: Severity::High,
                location: v
                    .get("selector")
                    .and_then(|s| s.as_str())
                    .map(String::from)
                    .or_else(|| Some(target.to_string())),
                line: None,
                cwe_ids: vec![],
                owasp_tags: vec![],
                fingerprint: None,
                raw: v,
            })
            .collect(),
        ScannerKind::Shcheck => {
            let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
                return Vec::new();
            };
            let mut out = Vec::new();
            if let Some(obj) = v.as_object() {
                for (url, entry) in obj {
                    if let Some(missing) = entry.get("missing").and_then(|m| m.as_array()) {
                        for hdr in missing.iter().filter_map(|x| x.as_str()) {
                            out.push(ScannerFinding {
                                tool: id.clone(),
                                rule_id: format!("shcheck.missing.{hdr}"),
                                title: format!("Missing HTTP security header: {hdr}"),
                                message: format!("Response at {url} lacks {hdr}"),
                                severity: Severity::Medium,
                                location: Some(url.clone()),
                                line: None,
                                cwe_ids: vec!["CWE-693".into()],
                                owasp_tags: vec!["OWASP-A05:2021".into()],
                                fingerprint: None,
                                raw: entry.clone(),
                            });
                        }
                    }
                }
            }
            out
        }
        ScannerKind::Testssl => serde_json::from_str::<Vec<Value>>(trimmed)
            .unwrap_or_default()
            .into_iter()
            .filter(|v| {
                matches!(
                    v.get("severity").and_then(|s| s.as_str()),
                    Some("CRITICAL" | "HIGH" | "MEDIUM")
                )
            })
            .map(|v| {
                let sev = match v.get("severity").and_then(|s| s.as_str()) {
                    Some("CRITICAL") => Severity::Critical,
                    Some("HIGH") => Severity::High,
                    _ => Severity::Medium,
                };
                ScannerFinding {
                    tool: id.clone(),
                    rule_id: v
                        .get("id")
                        .and_then(|x| x.as_str())
                        .unwrap_or("tls")
                        .to_string(),
                    title: format!(
                        "TLS issue: {}",
                        v.get("id").and_then(|x| x.as_str()).unwrap_or("config")
                    ),
                    message: v
                        .get("finding")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string(),
                    severity: sev,
                    location: Some(target.to_string()),
                    line: None,
                    cwe_ids: vec!["CWE-326".into()],
                    owasp_tags: vec!["OWASP-A02:2021".into()],
                    fingerprint: None,
                    raw: v,
                }
            })
            .collect(),
        ScannerKind::Ffuf => serde_json::from_str::<Value>(trimmed)
            .ok()
            .and_then(|v| v.get("results").and_then(|r| r.as_array()).cloned())
            .unwrap_or_default()
            .into_iter()
            .map(|v| ScannerFinding {
                tool: id.clone(),
                rule_id: "ffuf.discovered".into(),
                title: format!(
                    "Discovered endpoint (status {})",
                    v.get("status").and_then(|s| s.as_u64()).unwrap_or(0)
                ),
                message: v
                    .get("url")
                    .and_then(|u| u.as_str())
                    .unwrap_or(target)
                    .to_string(),
                severity: Severity::Low,
                location: v.get("url").and_then(|u| u.as_str()).map(String::from),
                line: None,
                cwe_ids: vec![],
                owasp_tags: vec![],
                fingerprint: None,
                raw: v,
            })
            .collect(),
        _ => Vec::new(),
    }
}
