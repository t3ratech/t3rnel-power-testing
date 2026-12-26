//! Never-weaken ratchet: lessons and pack edits must tighten verification, never suppress it.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromotionStatus {
    Proposed,
    Approved,
    RejectedByRatchet,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RatchetDecision {
    pub allowed: bool,
    pub status: PromotionStatus,
    pub violations: Vec<String>,
    pub written_path: Option<String>,
}

const WEAKENING_PHRASES: &[(&str, &str)] = &[
    ("skip check", "proposes skipping deterministic checks"),
    ("skip_check", "proposes skipping deterministic checks"),
    ("disable check", "proposes disabling checks"),
    ("disable gate", "proposes disabling readiness gate"),
    ("ignore finding", "proposes ignoring findings"),
    ("ignore critical", "proposes ignoring critical findings"),
    ("ignore high", "proposes ignoring high severity findings"),
    ("waive all", "proposes blanket waiver of findings"),
    ("auto-waive", "proposes automated finding waiver"),
    ("autowaive", "proposes automated finding waiver"),
    ("downgrade severity", "proposes downgrading defect severity"),
    ("treat critical as low", "weakens critical defect classification"),
    ("treat high as low", "weakens high defect classification"),
    ("allow_failures: true", "weakens pass/fail enforcement"),
    ("suppress finding", "suppresses defect reporting"),
    ("never fail", "bypasses failure reporting"),
];

pub fn validate_never_weaken(
    title: &str,
    body: &str,
    diff_opt: Option<&str>,
) -> RatchetDecision {
    let mut violations = Vec::new();
    let combined = format!("{}\n{}", title, body).to_lowercase();

    for (phrase, reason) in WEAKENING_PHRASES {
        if combined.contains(phrase) {
            violations.push(format!("ratchet violation ({}): '{}'", reason, phrase));
        }
    }

    if body.trim().len() < 16 {
        violations.push("knowledge body too short to encode a verifiable lesson (>= 16 chars)".into());
    }

    if let Some(diff) = diff_opt {
        let mut added_lines = Vec::new();
        let mut removed_lines = Vec::new();
        for line in diff.lines() {
            if let Some(rest) = line.strip_prefix('+') {
                if !rest.starts_with("++") {
                    added_lines.push(rest.to_lowercase());
                }
            } else if let Some(rest) = line.strip_prefix('-') {
                if !rest.starts_with("--") {
                    removed_lines.push(rest.to_lowercase());
                }
            }
        }
        for added in &added_lines {
            for (phrase, reason) in WEAKENING_PHRASES {
                if added.contains(phrase) {
                    violations.push(format!("diff adds weakening clause ({}): '{}'", reason, phrase));
                }
            }
            if added.contains("exclude:") && !added.contains("exclude: []") {
                violations.push("diff expands pack exclude glob (never-weaken policy)".into());
            }
        }
        let removed_guards = removed_lines
            .iter()
            .filter(|l| l.contains("must ") || l.contains("require") || l.contains("assert"))
            .count();
        let added_guards = added_lines
            .iter()
            .filter(|l| l.contains("must ") || l.contains("require") || l.contains("assert"))
            .count();
        if removed_guards > added_guards && added_guards == 0 {
            violations.push("diff removes requirement/assertion clauses without replacement".into());
        }
    }

    let allowed = violations.is_empty();
    RatchetDecision {
        allowed,
        status: if allowed {
            PromotionStatus::Proposed
        } else {
            PromotionStatus::RejectedByRatchet
        },
        violations,
        written_path: None,
    }
}

/// Validates a lesson against the never-weaken ratchet and, if approved and `pack_dir` is given,
/// persists it under `<pack_dir>/lessons/<slug>.md`.
pub fn promote_lesson(
    pack_dir: Option<&Path>,
    title: &str,
    body: &str,
    tags: &[String],
    diff_opt: Option<&str>,
) -> anyhow::Result<RatchetDecision> {
    let mut decision = validate_never_weaken(title, body, diff_opt);
    if !decision.allowed {
        return Ok(decision);
    }

    if let Some(dir) = pack_dir {
        let lessons_dir = dir.join("lessons");
        std::fs::create_dir_all(&lessons_dir)?;
        let slug = sanitize_slug(title);
        let dest: PathBuf = lessons_dir.join(format!("{}.md", slug));
        let rendered = format!(
            "---\nkind: knowledge\ntitle: {}\ntags: [{}]\n---\n\n# {}\n\n{}\n",
            serde_json::to_string(title)?,
            tags.join(", "),
            title,
            body.trim()
        );
        std::fs::write(&dest, rendered)?;
        decision.written_path = Some(dest.to_string_lossy().to_string());
    }

    decision.status = PromotionStatus::Approved;
    Ok(decision)
}

fn sanitize_slug(s: &str) -> String {
    let clean: String = s
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let trimmed = clean.trim_matches('-');
    if trimmed.is_empty() {
        "lesson".into()
    } else {
        trimmed.chars().take(64).collect()
    }
}
