//! Structured markdown experience records for agent memory across runs.

use crate::doc::{parse_markdown, MdDocument};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExperienceMeta {
    pub task_kind: String,
    #[serde(default)]
    pub surface_kind: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    pub outcome: String,
    #[serde(default = "default_conf")]
    pub confidence: f32,
    #[serde(default)]
    pub run_id: Option<String>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub supersedes: Option<String>,
}

fn default_conf() -> f32 {
    0.6
}

#[derive(Debug, Clone)]
pub struct Experience {
    pub meta: ExperienceMeta,
    pub doc: MdDocument,
    pub lesson: String,
    pub guidance: String,
    pub evidence: Vec<String>,
}

pub fn render_experience(
    meta: &ExperienceMeta,
    context: &str,
    action: &str,
    outcome: &str,
    lesson: &str,
    guidance: &str,
    evidence: &[String],
) -> String {
    let mut fm = String::new();
    fm.push_str("---\n");
    fm.push_str("kind: experience\n");
    fm.push_str(&format!(
        "task_kind: {}\n",
        serde_json::to_string(&meta.task_kind).unwrap_or_else(|_| "\"unknown\"".into())
    ));
    if let Some(sk) = &meta.surface_kind {
        fm.push_str(&format!(
            "surface_kind: {}\n",
            serde_json::to_string(sk).unwrap_or_else(|_| "\"surface\"".into())
        ));
    }
    if !meta.tags.is_empty() {
        fm.push_str(&format!(
            "tags: {}\n",
            serde_json::to_string(&meta.tags).unwrap_or_else(|_| "[]".into())
        ));
    }
    fm.push_str(&format!(
        "outcome: {}\n",
        serde_json::to_string(&meta.outcome).unwrap_or_else(|_| "\"unknown\"".into())
    ));
    fm.push_str(&format!("confidence: {}\n", meta.confidence));
    if let Some(r) = &meta.run_id {
        fm.push_str(&format!(
            "run_id: {}\n",
            serde_json::to_string(r).unwrap_or_else(|_| "\"\"".into())
        ));
    }
    fm.push_str("---\n\n");
    format!(
        "{}# Experience: {}\n\n## Context\n\n{}\n\n## Action\n\n{}\n\n## Outcome\n\n{}\n\n## Lesson\n\n{}\n\n## Guidance\n\n{}\n\n## Evidence\n\n{}\n",
        fm,
        meta.task_kind,
        context,
        action,
        outcome,
        lesson,
        guidance,
        evidence
            .iter()
            .map(|e| format!("- `{}`", e))
            .collect::<Vec<_>>()
            .join("\n")
    )
}

pub fn parse_experience(md: &str) -> Option<Experience> {
    let doc = parse_markdown(md);
    let kind = doc.front_matter.get("kind").and_then(|v| v.as_str());
    if kind != Some("experience") {
        return None;
    }
    let meta = ExperienceMeta {
        task_kind: doc
            .front_matter
            .get("task_kind")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown")
            .to_string(),
        surface_kind: doc
            .front_matter
            .get("surface_kind")
            .and_then(|v| v.as_str())
            .map(String::from),
        tags: doc
            .front_matter
            .get("tags")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
            .unwrap_or_default(),
        outcome: doc
            .front_matter
            .get("outcome")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown")
            .to_string(),
        confidence: doc
            .front_matter
            .get("confidence")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.6) as f32,
        run_id: doc
            .front_matter
            .get("run_id")
            .and_then(|v| v.as_str())
            .map(String::from),
        author: doc
            .front_matter
            .get("author")
            .and_then(|v| v.as_str())
            .map(String::from),
        supersedes: doc
            .front_matter
            .get("supersedes")
            .and_then(|v| v.as_str())
            .map(String::from),
    };
    let section = |name: &str| -> String {
        doc.sections
            .iter()
            .find(|s| s.heading.eq_ignore_ascii_case(name))
            .map(|s| s.text.clone())
            .unwrap_or_default()
    };
    let evidence = doc
        .sections
        .iter()
        .find(|s| s.heading.eq_ignore_ascii_case("Evidence"))
        .map(|s| {
            s.markdown
                .lines()
                .filter_map(|l| {
                    l.trim()
                        .trim_start_matches("- ")
                        .trim_matches('`')
                        .split_whitespace()
                        .next()
                        .filter(|w| w.len() >= 8)
                        .map(String::from)
                })
                .collect()
        })
        .unwrap_or_default();
    Some(Experience {
        lesson: section("Lesson"),
        guidance: section("Guidance"),
        evidence,
        meta,
        doc,
    })
}

/// Returns the isolated on-disk directory `<home_dir>/projects/<project_id>/experiences`.
pub fn project_experiences_dir(
    home_dir: &std::path::Path,
    project_id: t3rnel_power_testing_core::ProjectId,
) -> std::path::PathBuf {
    home_dir
        .join("projects")
        .join(project_id.to_string())
        .join("experiences")
}

/// Persists a structured experience markdown file strictly under the owning project's directory.
pub fn save_project_experience(
    home_dir: &std::path::Path,
    project_id: t3rnel_power_testing_core::ProjectId,
    slug: &str,
    markdown: &str,
) -> std::io::Result<std::path::PathBuf> {
    let dir = project_experiences_dir(home_dir, project_id);
    std::fs::create_dir_all(&dir)?;
    let clean_slug: String = slug
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let file_stem = clean_slug.trim_matches('-');
    let file_stem = if file_stem.is_empty() {
        "experience"
    } else {
        &file_stem[..file_stem.len().min(64)]
    };
    let dest = dir.join(format!("{file_stem}.md"));
    std::fs::write(&dest, markdown)?;
    Ok(dest)
}

/// Loads all parsed experience files strictly scoped to `project_id`.
pub fn load_project_experiences(
    home_dir: &std::path::Path,
    project_id: t3rnel_power_testing_core::ProjectId,
) -> Vec<Experience> {
    let dir = project_experiences_dir(home_dir, project_id);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut paths: Vec<std::path::PathBuf> = entries
        .filter_map(|e| e.ok().map(|x| x.path()))
        .filter(|p| p.is_file() && p.extension().and_then(|x| x.to_str()) == Some("md"))
        .collect();
    paths.sort();
    let mut out = Vec::new();
    for path in paths {
        if let Ok(raw) = std::fs::read_to_string(&path) {
            if let Some(exp) = parse_experience(&raw) {
                out.push(exp);
            }
        }
    }
    out
}

#[cfg(test)]
mod experience_tests {
    use super::*;
    use t3rnel_power_testing_core::ProjectId;

    #[test]
    fn experience_markdown_round_trips_and_isolates_by_project() {
        let home = tempfile::tempdir().unwrap();
        let proj_a = ProjectId::new();
        let proj_b = ProjectId::new();

        let meta = ExperienceMeta {
            task_kind: "explore_surface".into(),
            surface_kind: Some("web_consumer".into()),
            tags: vec!["critical".into(), "auth:jwt".into()],
            outcome: "finding_confirmed".into(),
            confidence: 0.9,
            run_id: Some("run-1".into()),
            author: Some("lorekeeper".into()),
            supersedes: None,
        };
        let md = render_experience(
            &meta,
            "Checkout admin route",
            "Submit empty bearer token",
            "finding_confirmed",
            "Missing 401 guard on /api/admin",
            "Assert 401 before mutation on every admin route",
            &["sha512:abcdef123456".into()],
        );
        save_project_experience(home.path(), proj_a, "admin-auth-guard", &md).unwrap();

        let a_exps = load_project_experiences(home.path(), proj_a);
        let b_exps = load_project_experiences(home.path(), proj_b);
        assert_eq!(a_exps.len(), 1);
        assert!(b_exps.is_empty());
        assert_eq!(a_exps[0].meta.task_kind, "explore_surface");
        assert!(a_exps[0].lesson.contains("Missing 401 guard"));
        assert!(a_exps[0].guidance.contains("Assert 401"));
    }
}
