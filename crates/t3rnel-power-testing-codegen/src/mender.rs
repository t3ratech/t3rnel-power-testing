//! Mender: synthesizes minimal, source-grounded fix proposals anchored to confirmed findings
//! and CodeIndex route/symbol locations without ever auto-committing.

use serde::{Deserialize, Serialize};
use similar::TextDiff;
use std::path::Path;
use t3rnel_power_testing_codeindex::CodeIndex;
use t3rnel_power_testing_core::{Finding, FindingStatus};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FixProposal {
    pub finding_id: String,
    pub title: String,
    pub target_file: Option<String>,
    pub matched_symbol: Option<String>,
    pub rationale: String,
    pub unified_diff: String,
    pub confidence: f32,
    pub auto_applied: bool,
}

/// Anchors a finding to a repository location via `CodeIndex` and produces a minimal
/// code patch diff when a concrete pattern matches, or an anchored advisory diff otherwise.
/// Always sets `auto_applied = false`.
pub fn propose_fix(
    finding: &Finding,
    index: &CodeIndex,
    repo_root: &Path,
) -> FixProposal {
    let lower_blob = format!(
        "{} {} {}",
        finding.title.to_lowercase(),
        finding.description.to_lowercase(),
        finding.repro.join(" ").to_lowercase()
    );

    let matched_route = index
        .files
        .iter()
        .flat_map(|f| {
            f.routes
                .iter()
                .filter(|r| r.path.len() > 1 && lower_blob.contains(&r.path.to_lowercase()))
                .map(move |r| (f.path.clone(), r.clone()))
        })
        .next();

    let matched_symbol = index
        .files
        .iter()
        .flat_map(|f| {
            f.symbols
                .iter()
                .filter(|s| {
                    lower_blob.contains(&s.name.to_lowercase())
                        || finding
                            .module
                            .as_deref()
                            .map(|m| f.path.to_lowercase().contains(&m.to_lowercase()))
                            .unwrap_or(false)
                })
                .map(move |s| (f.path.clone(), s.clone()))
        })
        .next();

    let (target_file, anchor_label, target_line) =
        if let Some((file, route)) = matched_route {
            let line_num = route.loc.rsplit(':').next().and_then(|s| s.parse::<usize>().ok());
            (Some(file), Some(format!("{} {}", route.method, route.path)), line_num)
        } else if let Some((file, sym)) = matched_symbol {
            let line_num = sym.loc.rsplit(':').next().and_then(|s| s.parse::<usize>().ok());
            (Some(file), Some(format!("{} {}", sym.kind, sym.name)), line_num)
        } else {
            (None, None, None)
        };

    let remediation_note = recommend_patch_snippet(finding);
    let mut synthesized_code_patch = false;

    let unified_diff = if let Some(rel) = &target_file {
        let full = repo_root.join(rel);
        if let Ok(src) = std::fs::read_to_string(&full) {
            let lines: Vec<String> = src.lines().map(String::from).collect();
            let anchor = target_line.unwrap_or(1).saturating_sub(1).min(lines.len());
            if let Some(patched) = apply_structured_patch(&lines, anchor, finding) {
                synthesized_code_patch = true;
                render_unified_diff(rel, &lines, &patched)
            } else {
                let indent = lines
                    .get(anchor)
                    .map(|l| l.chars().take_while(|c| c.is_whitespace()).collect::<String>())
                    .unwrap_or_default();
                let mut patched = lines.clone();
                let comment_prefix = if rel.ends_with(".py") || rel.ends_with(".sh") {
                    "#"
                } else {
                    "//"
                };
                patched.insert(
                    anchor,
                    format!(
                        "{indent}{comment_prefix} Remediation ({}): {}",
                        finding.source, remediation_note
                    ),
                );
                render_unified_diff(rel, &lines, &patched)
            }
        } else {
            fallback_advisory_diff(rel, anchor_label.as_deref(), &remediation_note)
        }
    } else {
        fallback_advisory_diff("UNLOCATED_TARGET", anchor_label.as_deref(), &remediation_note)
    };

    let mut confidence = match (finding.status, &target_file) {
        (FindingStatus::Confirmed, Some(_)) => 0.85,
        (FindingStatus::Reproduced, Some(_)) => 0.72,
        (_, Some(_)) => 0.55,
        _ => 0.30,
    };
    if synthesized_code_patch {
        confidence = (confidence + 0.08_f32).min(0.95);
    }

    FixProposal {
        finding_id: finding.id.to_string(),
        title: format!("Proposed fix for: {}", finding.title),
        target_file,
        matched_symbol: anchor_label,
        rationale: format!(
            "Grounded {} finding ({:?}) — {}",
            finding.source, finding.severity, remediation_note
        ),
        unified_diff,
        confidence,
        auto_applied: false,
    }
}

fn render_unified_diff(rel: &str, old_lines: &[String], new_lines: &[String]) -> String {
    let old_text = old_lines.join("\n") + "\n";
    let new_text = new_lines.join("\n") + "\n";
    TextDiff::from_lines(&old_text, &new_text)
        .unified_diff()
        .header(&format!("a/{rel}"), &format!("b/{rel}"))
        .to_string()
}

fn apply_structured_patch(
    lines: &[String],
    anchor: usize,
    finding: &Finding,
) -> Option<Vec<String>> {
    let src = finding.source.as_str();
    let title = finding.title.to_ascii_lowercase();
    let window_start = anchor.saturating_sub(4);
    let window_end = (anchor + 12).min(lines.len());
    let mut patched = lines.to_vec();

    if src.starts_with("A11Y-001") || title.contains("alt") {
        for line in &mut patched[window_start..window_end] {
            if line.contains("<img") && !line.contains("alt=") {
                *line = line.replacen("<img", "<img alt=\"\"", 1);
                return Some(patched);
            }
        }
    }

    if src.starts_with("A11Y-002") || title.contains("label") {
        for line in &mut patched[window_start..window_end] {
            if line.contains("<input") && !line.contains("aria-label") {
                *line = line.replacen("<input", "<input aria-label=\"Search\"", 1);
                return Some(patched);
            }
        }
    }

    if src.starts_with("A11Y-003") || title.contains("accessible name") {
        for line in &mut patched[window_start..window_end] {
            if line.contains("<button") && !line.contains("aria-label") {
                *line = line.replacen("<button", "<button aria-label=\"Action\"", 1);
                return Some(patched);
            }
        }
    }

    if src.starts_with("I18N-002") || title.contains("rtl") {
        for line in &mut patched[window_start..window_end] {
            if line.contains("<html") && !line.contains("dir=") {
                *line = line.replacen("<html", "<html dir=\"rtl\"", 1);
                return Some(patched);
            }
        }
    }

    if src.starts_with("API-002") || title.contains("stack trace") || title.contains("backtrace") {
        for line in &mut patched[window_start..window_end] {
            if line.contains("stack backtrace") || line.contains("panic at") {
                let indent: String = line.chars().take_while(|c| c.is_whitespace()).collect();
                *line = format!("{indent}\"error\": \"internal_server_error\"");
                return Some(patched);
            }
        }
    }

    if src.starts_with("PRES-002") || title.contains("lorem") {
        for line in &mut patched[window_start..window_end] {
            if line.to_ascii_lowercase().contains("lorem ipsum") {
                *line = line.replace("Lorem ipsum dolor sit amet", "Verified product summary");
                if line != &lines[window_start] || lines.iter().any(|l| l.contains("Lorem ipsum")) {
                    return Some(patched);
                }
            }
        }
    }

    None
}

fn recommend_patch_snippet(finding: &Finding) -> String {
    let src = finding.source.as_str();
    let title = finding.title.to_lowercase();
    if src.starts_with("A11Y-001") || title.contains("alt") {
        "Add descriptive alt=\"...\" attribute (or alt=\"\" if decorative) to <img>".into()
    } else if src.starts_with("A11Y-002") || title.contains("unlabelled") {
        "Associate <label for=...> or aria-label on interactive form input/button".into()
    } else if src.starts_with("I18N-002") || title.contains("rtl") {
        "Set dir=\"rtl\" on <html> root element for Arabic/Hebrew/Persian/Urdu locales".into()
    } else if src.starts_with("SEC-002") || title.contains("query") {
        "Move credential/token from URL query parameter to Authorization header or HttpOnly cookie"
            .into()
    } else if src.starts_with("SEC-003")
        || src.starts_with("NET-005")
        || title.contains("hsts")
        || title.contains("csp")
        || title.contains("clickjacking")
    {
        "Attach X-Content-Type-Options, X-Frame-Options, and Content-Security-Policy middleware headers".into()
    } else if src.starts_with("API-002") || title.contains("stack trace") {
        "Sanitize 5xx error handler response to omit internal stack frames and SQL errors".into()
    } else if src.starts_with("API-004") || title.contains("unauthorized") || title.contains("auth") {
        "Apply authentication/role guard middleware returning 401/403 before handler".into()
    } else if src.starts_with("PRES-002") || title.contains("lorem") || title.contains("placeholder") {
        "Replace placeholder/lorem copy with verified domain copy before release".into()
    } else {
        format!("Enforce invariant from finding: {}", finding.title)
    }
}

fn fallback_advisory_diff(rel: &str, symbol: Option<&str>, note: &str) -> String {
    let anchor = symbol.unwrap_or("module-entry");
    format!(
        "--- a/{rel}\n+++ b/{rel}\n@@ -1,1 +1,2 @@\n+/* Patch target [{anchor}]: {note} */\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use t3rnel_power_testing_codeindex::{IndexedFile, Route, Symbol};
    use t3rnel_power_testing_core::{FindingId, ProjectId, RunId, Severity};

    #[test]
    fn synthesizes_real_img_alt_patch_and_keeps_auto_applied_false() {
        let dir = tempfile::tempdir().unwrap();
        let src_path = dir.path().join("src/home.tsx");
        std::fs::create_dir_all(src_path.parent().unwrap()).unwrap();
        std::fs::write(
            &src_path,
            "export function Hero() {\n  return <img src=\"/hero.png\" />;\n}\n",
        )
        .unwrap();

        let index = CodeIndex {
            root: dir.path().to_path_buf(),
            files: vec![IndexedFile {
                path: "src/home.tsx".into(),
                lang: "typescript".into(),
                routes: vec![Route {
                    method: "GET".into(),
                    path: "/hero".into(),
                    loc: "src/home.tsx:2".into(),
                    auth: None,
                }],
                symbols: vec![Symbol {
                    name: "Hero".into(),
                    kind: "function".into(),
                    loc: "src/home.tsx:1".into(),
                }],
                permissions: vec![],
                secrets_suspect: vec![],
            }],
            route_map: Default::default(),
        };

        let finding = Finding {
            id: FindingId::new(),
            project_id: ProjectId::new(),
            run_id: RunId::new(),
            cycle: Some(1),
            title: "A11Y-001: 1 image missing alt on /hero".into(),
            description: "Hero component renders img without alt".into(),
            severity: Severity::High,
            status: FindingStatus::Confirmed,
            source: "A11Y-001".into(),
            surface: None,
            state_fingerprint: None,
            repro: vec!["GET /hero".into()],
            evidence: vec![],
            judge: None,
            flake: None,
            module: Some("home.tsx".into()),
            claim_ids: vec![],
            owner_hint: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };

        let prop = propose_fix(&finding, &index, dir.path());
        assert!(!prop.auto_applied);
        assert!(prop.unified_diff.contains("+  return <img alt=\"\" src=\"/hero.png\" />;"));
        assert!(!prop.unified_diff.contains("TODO"));
    }
}
