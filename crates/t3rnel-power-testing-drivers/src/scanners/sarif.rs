//! SARIF 2.1.0 parser and finding normalizer for static, secret, and DAST scanners.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use t3rnel_power_testing_core::Severity;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScannerFinding {
    pub tool: String,
    pub rule_id: String,
    pub title: String,
    pub message: String,
    pub severity: Severity,
    pub location: Option<String>,
    pub line: Option<u32>,
    #[serde(default)]
    pub cwe_ids: Vec<String>,
    #[serde(default)]
    pub owasp_tags: Vec<String>,
    pub fingerprint: Option<String>,
    #[serde(default)]
    pub raw: Value,
}

/// Parses a SARIF 2.1.0 JSON document into normalized `ScannerFinding` entries.
pub fn parse_sarif(tool_hint: &str, raw_json: &str) -> Result<Vec<ScannerFinding>> {
    let trimmed = raw_json.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let doc: Value = serde_json::from_str(trimmed).context("parse SARIF 2.1.0 JSON")?;
    let runs = doc
        .get("runs")
        .and_then(|r| r.as_array())
        .ok_or_else(|| anyhow::anyhow!("SARIF document missing 'runs' array"))?;

    let mut out = Vec::new();
    for run in runs {
        let driver = run.pointer("/tool/driver");
        let tool_name = driver
            .and_then(|d| d.get("name"))
            .and_then(|n| n.as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(tool_hint)
            .to_string();

        let mut rules: Vec<&Value> = Vec::new();
        if let Some(arr) = driver.and_then(|d| d.get("rules")).and_then(|r| r.as_array()) {
            rules.extend(arr.iter());
        }
        if let Some(exts) = run.pointer("/tool/extensions").and_then(|e| e.as_array()) {
            for ext in exts {
                if let Some(arr) = ext.get("rules").and_then(|r| r.as_array()) {
                    rules.extend(arr.iter());
                }
            }
        }

        let Some(results) = run.get("results").and_then(|r| r.as_array()) else {
            continue;
        };

        for res in results {
            let rule_id = res
                .get("ruleId")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("unknown-rule")
                .to_string();

            let rule_meta = res
                .get("ruleIndex")
                .and_then(|i| i.as_u64())
                .and_then(|idx| rules.get(idx as usize).copied())
                .or_else(|| {
                    rules
                        .iter()
                        .copied()
                        .find(|r| r.get("id").and_then(|v| v.as_str()) == Some(rule_id.as_str()))
                });

            let title = rule_meta
                .and_then(|r| {
                    r.pointer("/shortDescription/text")
                        .or_else(|| r.get("name"))
                        .and_then(|v| v.as_str())
                })
                .unwrap_or(rule_id.as_str())
                .to_string();

            let message = res
                .pointer("/message/text")
                .or_else(|| res.pointer("/message/markdown"))
                .and_then(|v| v.as_str())
                .unwrap_or(title.as_str())
                .to_string();

            let severity = map_sarif_severity(res, rule_meta);
            let (location, line) = extract_location(res);
            let (cwe_ids, owasp_tags) = collect_security_tags(res, rule_meta, &message);
            let fingerprint = extract_fingerprint(res);

            out.push(ScannerFinding {
                tool: tool_name.clone(),
                rule_id,
                title,
                message,
                severity,
                location,
                line,
                cwe_ids,
                owasp_tags,
                fingerprint,
                raw: res.clone(),
            });
        }
    }

    Ok(out)
}

fn map_sarif_severity(res: &Value, rule: Option<&Value>) -> Severity {
    let sec_score = res
        .pointer("/properties/security-severity")
        .or_else(|| rule.and_then(|r| r.pointer("/properties/security-severity")))
        .and_then(|v| {
            v.as_f64()
                .or_else(|| v.as_str().and_then(|s| s.parse::<f64>().ok()))
        });
    if let Some(score) = sec_score {
        return if score >= 9.0 {
            Severity::Critical
        } else if score >= 7.0 {
            Severity::High
        } else if score >= 4.0 {
            Severity::Medium
        } else {
            Severity::Low
        };
    }

    let level = res
        .get("level")
        .and_then(|l| l.as_str())
        .or_else(|| rule.and_then(|r| r.pointer("/defaultConfiguration/level").and_then(|l| l.as_str())))
        .unwrap_or("warning")
        .to_ascii_lowercase();

    match level.as_str() {
        "error" | "critical" => Severity::High,
        "warning" => Severity::Medium,
        "note" | "none" => Severity::Low,
        _ => Severity::Medium,
    }
}

fn extract_location(res: &Value) -> (Option<String>, Option<u32>) {
    let Some(loc) = res.pointer("/locations/0") else {
        return (None, None);
    };
    let uri = loc
        .pointer("/physicalLocation/artifactLocation/uri")
        .and_then(|v| v.as_str())
        .map(String::from)
        .or_else(|| {
            loc.pointer("/logicalLocations/0/fullyQualifiedName")
                .or_else(|| loc.pointer("/logicalLocations/0/name"))
                .and_then(|v| v.as_str())
                .map(String::from)
        });
    let line = loc
        .pointer("/physicalLocation/region/startLine")
        .and_then(|v| v.as_u64())
        .map(|n| n as u32);
    (uri, line)
}

fn extract_fingerprint(res: &Value) -> Option<String> {
    for ptr in ["/partialFingerprints", "/fingerprints"] {
        if let Some(obj) = res.pointer(ptr).and_then(|v| v.as_object()) {
            if let Some((_, val)) = obj.iter().next() {
                if let Some(s) = val.as_str() {
                    if !s.trim().is_empty() {
                        return Some(s.to_string());
                    }
                }
            }
        }
    }
    None
}

fn collect_security_tags(
    res: &Value,
    rule: Option<&Value>,
    message: &str,
) -> (Vec<String>, Vec<String>) {
    let mut blobs = vec![message.to_string()];
    for src in [Some(res), rule].into_iter().flatten() {
        if let Some(tags) = src.pointer("/properties/tags").and_then(|v| v.as_array()) {
            for t in tags {
                if let Some(s) = t.as_str() {
                    blobs.push(s.to_string());
                }
            }
        }
        for key in ["cwe", "cwes"] {
            if let Some(arr) = src.pointer(&format!("/properties/{key}")).and_then(|v| v.as_array()) {
                for item in arr {
                    if let Some(s) = item.as_str() {
                        blobs.push(s.to_string());
                    }
                }
            }
        }
    }

    let mut cwes = Vec::new();
    let mut owasp = Vec::new();
    for text in blobs {
        for token in text.split(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != ':' && c != '_') {
            let up = token.to_ascii_uppercase();
            if let Some(num) = up.strip_prefix("CWE-") {
                // Tags such as "CWE-89: SQL Injection" arrive as "CWE-89:" after splitting.
                let num = num.trim_end_matches(':');
                if !num.is_empty() && num.chars().all(|c| c.is_ascii_digit()) {
                    let norm = format!("CWE-{num}");
                    if !cwes.contains(&norm) {
                        cwes.push(norm);
                    }
                }
            } else if (up.starts_with("OWASP")
                || (up.starts_with('A')
                    && up.len() >= 8
                    && up[1..3].chars().all(|c| c.is_ascii_digit())
                    && up.as_bytes()[3] == b':'))
                && !owasp.contains(&up)
            {
                owasp.push(up);
            }
        }
    }
    (cwes, owasp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_semgrep_sarif_fixture_with_cwe_and_location() {
        let sarif = r#"{
          "version": "2.1.0",
          "runs": [{
            "tool": {
              "driver": {
                "name": "Semgrep OSS",
                "rules": [{
                  "id": "rust.sqlx.sqli",
                  "shortDescription": { "text": "Unsanitized SQL formatting" },
                  "properties": {
                    "security-severity": "9.1",
                    "tags": ["CWE-89: SQL Injection", "OWASP-A03:2021"]
                  }
                }]
              }
            },
            "results": [{
              "ruleId": "rust.sqlx.sqli",
              "level": "error",
              "message": { "text": "Query built with format! permits SQL injection" },
              "locations": [{
                "physicalLocation": {
                  "artifactLocation": { "uri": "src/db.rs" },
                  "region": { "startLine": 42 }
                }
              }],
              "partialFingerprints": { "primaryLocationLineHash": "abc123" }
            }]
          }]
        }"#;

        let findings = parse_sarif("semgrep", sarif).expect("valid sarif");
        assert_eq!(findings.len(), 1);
        let f = &findings[0];
        assert_eq!(f.tool, "Semgrep OSS");
        assert_eq!(f.rule_id, "rust.sqlx.sqli");
        assert_eq!(f.severity, Severity::Critical);
        assert_eq!(f.location.as_deref(), Some("src/db.rs"));
        assert_eq!(f.line, Some(42));
        assert_eq!(f.cwe_ids, vec!["CWE-89"]);
        assert_eq!(f.owasp_tags, vec!["OWASP-A03:2021"]);
        assert_eq!(f.fingerprint.as_deref(), Some("abc123"));
    }

    #[test]
    fn parses_trivy_and_empty_sarif_runs() {
        let trivy = r#"{
          "version": "2.1.0",
          "runs": [{
            "tool": { "driver": { "name": "Trivy" } },
            "results": [{
              "ruleId": "CVE-2025-0001",
              "level": "warning",
              "message": { "text": "Upgrade openssl to patched version (CWE-787)" },
              "locations": [{
                "physicalLocation": {
                  "artifactLocation": { "uri": "Cargo.lock" },
                  "region": { "startLine": 120 }
                }
              }]
            }]
          }]
        }"#;
        let out = parse_sarif("trivy", trivy).unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].severity, Severity::Medium);
        assert_eq!(out[0].cwe_ids, vec!["CWE-787"]);
        assert!(parse_sarif("trivy", "").unwrap().is_empty());
    }
}
