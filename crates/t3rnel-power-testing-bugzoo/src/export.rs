//! SARIF 2.1.0 and JUnit XML report exporters for CI/CD integrations.

use crate::Report;
use anyhow::Result;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::fmt::Write as _;

const SARIF_SCHEMA: &str =
    "https://raw.githubusercontent.com/oasis-tcs/sarif-spec/main/sarif-2.1/schema/sarif-schema-2.1.0.json";

/// Renders a run report as a SARIF 2.1.0 JSON document.
pub fn render_sarif(report: &Report) -> Result<String> {
    let mut seen_rules = BTreeSet::new();
    let mut rules = Vec::new();
    let mut results = Vec::new();

    for f in &report.findings {
        let rule_id = if f.source.trim().is_empty() {
            "t3pt/finding".to_string()
        } else {
            f.source.clone()
        };
        if seen_rules.insert(rule_id.clone()) {
            rules.push(json!({
                "id": rule_id,
                "name": rule_id,
                "shortDescription": { "text": f.title },
                "fullDescription": { "text": f.description },
                "defaultConfiguration": {
                    "level": sarif_level(&f.severity)
                },
                "properties": {
                    "tags": ["t3rnel-power-testing"]
                }
            }));
        }

        let mut msg = format!("[{}] {}", f.severity.to_ascii_uppercase(), f.title);
        if !f.description.trim().is_empty() {
            msg.push_str(": ");
            msg.push_str(f.description.trim());
        }

        let artifact_uri = f
            .module
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| f.repro.first().map(|s| s.as_str()).filter(|s| !s.trim().is_empty()));

        let locations: Vec<Value> = artifact_uri
            .map(|uri| {
                vec![json!({
                    "physicalLocation": {
                        "artifactLocation": { "uri": uri }
                    }
                })]
            })
            .unwrap_or_default();

        let mut entry = json!({
            "ruleId": rule_id,
            "level": sarif_level(&f.severity),
            "message": { "text": msg },
            "partialFingerprints": {
                "findingId/v1": f.id.to_string(),
            },
            "properties": {
                "finding_id": f.id.to_string(),
                "status": f.status,
                "severity": f.severity,
                "module": f.module,
                "owner_hint": f.owner_hint,
                "claim_ids": f.claim_ids,
                "repro": f.repro,
                "judge_reproduced": f.judge_reproduced,
            }
        });
        if !locations.is_empty() {
            entry["locations"] = Value::Array(locations);
        }
        results.push(entry);
    }

    let doc = json!({
        "$schema": SARIF_SCHEMA,
        "version": "2.1.0",
        "runs": [
            {
                "tool": {
                    "driver": {
                        "name": "t3rnel-power-testing",
                        "semanticVersion": env!("CARGO_PKG_VERSION"),
                        "informationUri": "https://github.com/t3ratech/t3rnel-power-testing",
                        "rules": rules,
                    }
                },
                "automationDetails": {
                    "id": format!("{}/{}", report.project_id, report.run_id),
                    "description": {
                        "text": format!("Run '{}' ({}) verdict {}", report.run_name, report.run_state, report.verdict)
                    }
                },
                "results": results,
                "properties": {
                    "run_id": report.run_id.to_string(),
                    "project_id": report.project_id.to_string(),
                    "verdict": report.verdict,
                    "cycles": report.cycles,
                    "claims": report.claims,
                    "gate": report.gate,
                }
            }
        ]
    });

    Ok(serde_json::to_string_pretty(&doc)?)
}

/// Renders a run report as JUnit XML suitable for CI test-result parsers.
pub fn render_junit(report: &Report) -> Result<String> {
    let mut failing_findings = 0usize;
    for f in &report.findings {
        if !is_non_blocking_status(&f.status) {
            failing_findings += 1;
        }
    }
    let claim_violated = report.claims.violated;
    let total_tests = report.findings.len() + 1; // findings + release gate summary testcase
    let gate_failed = usize::from(report.gate.as_ref().is_some_and(|g| !g.passed));
    let total_failures = failing_findings + gate_failed;

    let mut xml = String::new();
    xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    let _ = writeln!(
        xml,
        "<testsuites name=\"t3rnel-power-testing\" tests=\"{}\" failures=\"{}\" errors=\"0\">",
        total_tests, total_failures
    );

    let _ = writeln!(
        xml,
        "  <testsuite name=\"{}\" tests=\"{}\" failures=\"{}\" errors=\"0\" timestamp=\"{}\">",
        xml_escape(&report.run_name),
        total_tests,
        total_failures,
        xml_escape(&report.generated_at.to_rfc3339())
    );

    let gate_passed = report.gate.as_ref().map(|g| g.passed).unwrap_or(report.verdict == "PASS");
    let gate_reasons = report
        .gate
        .as_ref()
        .map(|g| g.reasons.join("; "))
        .unwrap_or_else(|| format!("claims verified={} violated={}", report.claims.verified, claim_violated));
    if gate_passed {
        xml.push_str("    <testcase classname=\"t3pt.gate\" name=\"release_gate\"/>\n");
    } else {
        xml.push_str("    <testcase classname=\"t3pt.gate\" name=\"release_gate\">\n");
        let _ = writeln!(
            xml,
            "      <failure message=\"{}\" type=\"GateFailure\">{}</failure>",
            xml_escape(&format!("Release gate {}: {}", report.verdict, gate_reasons)),
            xml_escape(&gate_reasons)
        );
        xml.push_str("    </testcase>\n");
    }

    for f in &report.findings {
        let classname = format!(
            "t3pt.finding.{}",
            if f.source.trim().is_empty() {
                "general"
            } else {
                f.source.as_str()
            }
        );
        if is_non_blocking_status(&f.status) {
            let _ = writeln!(
                xml,
                "    <testcase classname=\"{}\" name=\"{}\">\n      <skipped message=\"status={}\"/>\n    </testcase>",
                xml_escape(&classname),
                xml_escape(&f.title),
                xml_escape(&f.status)
            );
        } else {
            let body = format!(
                "id={}\nseverity={}\nstatus={}\nmodule={}\nrepro={}\ndescription={}",
                f.id,
                f.severity,
                f.status,
                f.module.as_deref().unwrap_or("-"),
                f.repro.join(" | "),
                f.description
            );
            let _ = writeln!(
                xml,
                "    <testcase classname=\"{}\" name=\"{}\">",
                xml_escape(&classname),
                xml_escape(&f.title)
            );
            let _ = writeln!(
                xml,
                "      <failure message=\"{}\" type=\"{}\">{}</failure>",
                xml_escape(&format!("[{}] {}", f.severity, f.title)),
                xml_escape(&f.severity),
                xml_escape(&body)
            );
            xml.push_str("    </testcase>\n");
        }
    }

    xml.push_str("  </testsuite>\n</testsuites>\n");
    Ok(xml)
}

fn sarif_level(severity: &str) -> &'static str {
    match severity.to_ascii_lowercase().as_str() {
        "critical" | "high" => "error",
        "medium" => "warning",
        _ => "note",
    }
}

fn is_non_blocking_status(status: &str) -> bool {
    matches!(
        status.to_ascii_lowercase().as_str(),
        "rejected" | "duplicate" | "fixed" | "waived"
    )
}

fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\t' | '\n' | '\r' => out.push(ch),
            c if (c as u32) < 0x20 => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ClaimRollup, GateSummary, ReportFinding, ReportSummary};
    use std::collections::BTreeMap;
    use t3rnel_power_testing_core::{FindingId, ProjectId, RunId};

    fn sample_report() -> Report {
        Report {
            run_id: RunId::new(),
            project_id: ProjectId::new(),
            run_name: "Smoke <Run> & Check".into(),
            run_state: "gated".into(),
            cycles: 2,
            generated_at: chrono::Utc::now(),
            verdict: "FAIL".into(),
            summary: ReportSummary {
                total_findings: 2,
                by_severity: BTreeMap::from([("high".into(), 1), ("low".into(), 1)]),
                by_status: BTreeMap::from([("confirmed".into(), 1), ("waived".into(), 1)]),
                confirmed: 1,
                reproduced: 0,
                flaky: 0,
            },
            findings: vec![
                ReportFinding {
                    id: FindingId::new(),
                    title: "Broken checkout button & <XSS>".into(),
                    description: "Button does not submit \"order\"".into(),
                    severity: "high".into(),
                    status: "confirmed".into(),
                    source: "UX-001".into(),
                    module: Some("checkout".into()),
                    repro: vec!["Click Submit".into()],
                    owner_hint: Some("web-team".into()),
                    claim_ids: vec![],
                    judge_reproduced: Some(true),
                },
                ReportFinding {
                    id: FindingId::new(),
                    title: "Minor contrast note".into(),
                    description: "Waived".into(),
                    severity: "low".into(),
                    status: "waived".into(),
                    source: "A11Y-002".into(),
                    module: None,
                    repro: vec![],
                    owner_hint: None,
                    claim_ids: vec![],
                    judge_reproduced: None,
                },
            ],
            claims: ClaimRollup {
                total: 3,
                verified: 2,
                violated: 1,
                untestable: 0,
                not_yet_tested: 0,
                coverage: 2.0 / 3.0,
            },
            gate: Some(GateSummary {
                passed: false,
                reasons: vec!["1 high finding > 0".into()],
                evaluated_at: chrono::Utc::now(),
            }),
        }
    }

    #[test]
    fn sarif_export_is_valid_2_1_0_schema() {
        let rep = sample_report();
        let raw = render_sarif(&rep).expect("render_sarif");
        let parsed: Value = serde_json::from_str(&raw).expect("valid sarif json");
        assert_eq!(parsed["version"], "2.1.0");
        assert_eq!(parsed["runs"][0]["tool"]["driver"]["name"], "t3rnel-power-testing");
        assert_eq!(parsed["runs"][0]["results"][0]["ruleId"], "UX-001");
        assert_eq!(parsed["runs"][0]["results"][0]["level"], "error");
        assert_eq!(parsed["runs"][0]["results"][1]["level"], "note");
    }

    #[test]
    fn junit_export_escapes_xml_and_counts_failures() {
        let rep = sample_report();
        let xml = render_junit(&rep).expect("render_junit");
        assert!(xml.contains("tests=\"3\" failures=\"2\""));
        assert!(xml.contains("Smoke &lt;Run&gt; &amp; Check"));
        assert!(xml.contains("Broken checkout button &amp; &lt;XSS&gt;"));
        assert!(xml.contains("<skipped message=\"status=waived\"/>"));
        assert!(xml.contains("<failure "));
    }
}
