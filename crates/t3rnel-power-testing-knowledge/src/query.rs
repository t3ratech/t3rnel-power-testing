//! Lexical + confidence ranking query engine over knowledge packs and experiences.

use crate::doc::DocKind;
use crate::experience::Experience;
use crate::pack::{KnowledgePack, PackDoc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Hit {
    pub pack: String,
    pub rel_path: String,
    pub title: String,
    pub kind: String,
    pub score: f32,
    pub snippet: String,
    pub span_id: Option<String>,
}

pub fn query(packs: &[KnowledgePack], q: &str, limit: usize) -> Vec<Hit> {
    let mut hits = Vec::new();
    for pack in packs {
        for d in pack.search(q, limit * 2) {
            let score = score_doc(d, q);
            let snippet = make_snippet(d, q);
            hits.push(Hit {
                pack: pack.manifest.name.clone(),
                rel_path: d.rel_path.clone(),
                title: d.doc.title.clone(),
                kind: kind_str(d.doc.kind),
                score,
                snippet,
                span_id: best_section(d, q).map(|s| s.span_id.clone()),
            });
        }
    }
    hits.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
    hits.truncate(limit);
    hits
}

/// Search by each word of `q` (split on `.`, `_`, `-` and spaces), keeping a document's best
/// score. A task kind such as `explore.surface` never appears verbatim in prose, so a phrase
/// search over it found nothing and the pack never reached a prompt.
pub fn query_terms(packs: &[KnowledgePack], q: &str, limit: usize) -> Vec<Hit> {
    let mut best: std::collections::BTreeMap<(String, String), Hit> = Default::default();
    let terms: Vec<&str> = q
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| t.len() >= 3)
        .collect();
    let terms = if terms.is_empty() { vec![q] } else { terms };
    for term in terms {
        for h in query(packs, term, limit) {
            let key = (h.pack.clone(), h.rel_path.clone());
            match best.get(&key) {
                Some(prev) if prev.score >= h.score => {}
                _ => {
                    best.insert(key, h);
                }
            }
        }
    }
    let mut hits: Vec<Hit> = best.into_values().collect();
    hits.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
    hits.truncate(limit);
    hits
}

fn score_doc(d: &PackDoc, q: &str) -> f32 {
    let ql = q.to_lowercase();
    let mut score = 0.0f32;
    if d.doc.title.to_lowercase().contains(&ql) {
        score += 5.0;
    }
    let body: String = d
        .doc
        .sections
        .iter()
        .map(|s| s.text.to_lowercase())
        .collect::<Vec<_>>()
        .join(" ");
    let occurrences = body.matches(&ql).count() as f32;
    score += occurrences.min(10.0);
    score += match d.doc.kind {
        DocKind::Spec | DocKind::Legal => 1.0,
        DocKind::Experience => 0.5,
        _ => 0.0,
    };
    score
}

fn make_snippet(d: &PackDoc, q: &str) -> String {
    let ql = q.to_lowercase();
    for sec in &d.doc.sections {
        let lower = sec.text.to_lowercase();
        if let Some(pos) = lower.find(&ql) {
            let raw_start = pos.saturating_sub(80).min(sec.text.len());
            let raw_end = (pos + ql.len() + 80).min(sec.text.len());
            let mut start = raw_start;
            while start > 0 && !sec.text.is_char_boundary(start) {
                start -= 1;
            }
            let mut end = raw_end;
            while end < sec.text.len() && !sec.text.is_char_boundary(end) {
                end += 1;
            }
            return format!("...{}...", &sec.text[start..end]);
        }
    }
    d.blurb.chars().take(200).collect()
}

fn best_section<'a>(d: &'a PackDoc, q: &str) -> Option<&'a crate::doc::MdSection> {
    let ql = q.to_lowercase();
    d.doc.sections.iter().find(|s| s.text.to_lowercase().contains(&ql))
}

fn kind_str(k: DocKind) -> String {
    serde_json::to_value(k)
        .ok()
        .and_then(|v| v.as_str().map(String::from))
        .unwrap_or_else(|| "other".into())
}

pub fn relevant_experiences<'a>(
    experiences: &'a [Experience],
    task_kind: &str,
    surface_kind: Option<&str>,
    limit: usize,
) -> Vec<&'a Experience> {
    let mut scored: Vec<(f32, &Experience)> = experiences
        .iter()
        .filter_map(|e| {
            let mut s = 0.0f32;
            if e.meta.task_kind == task_kind {
                s += 3.0;
            }
            if let (Some(want), Some(have)) = (surface_kind, e.meta.surface_kind.as_deref()) {
                if want == have {
                    s += 1.0;
                }
            }
            s += e.meta.confidence;
            if e.meta.outcome == "success" {
                s += 0.5;
            }
            if s > 0.0 {
                Some((s, e))
            } else {
                None
            }
        })
        .collect();
    scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    scored.into_iter().take(limit).map(|(_, e)| e).collect()
}

pub fn memory_digest(
    packs: &[KnowledgePack],
    experiences: &[Experience],
    task_kind: &str,
    max_chars: usize,
) -> String {
    let mut out = String::new();
    let exps = relevant_experiences(experiences, task_kind, None, 5);
    if !exps.is_empty() {
        out.push_str("## Relevant experience\n\n");
        for e in exps {
            out.push_str(&format!("- **{}** ({}): {}\n", e.meta.task_kind, e.meta.outcome, e.lesson));
            if !e.guidance.is_empty() {
                out.push_str(&format!("  -> {}\n", e.guidance));
            }
        }
        out.push('\n');
    }
    let hits = query_terms(packs, task_kind, 5);
    if !hits.is_empty() {
        out.push_str("## Knowledge\n\n");
        for h in hits {
            out.push_str(&format!("- [{}] {} - {}\n", h.kind, h.title, h.snippet));
        }
    }
    out.chars().take(max_chars).collect()
}

#[cfg(test)]
mod query_terms_tests {
    use super::*;

    #[test]
    fn task_kind_terms_find_prose_docs_that_the_phrase_misses() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("pack.yaml"), "name: t\nversion: 1.0.0\n").unwrap();
        std::fs::write(
            dir.path().join("explore.md"),
            "# Exploring signed-in states\n\nExplore every surface as each persona.\n",
        )
        .unwrap();
        std::fs::write(dir.path().join("other.md"), "# Billing\n\nInvoices only.\n").unwrap();
        let pack = KnowledgePack::load(dir.path()).unwrap();
        let packs = [pack];
        assert!(query(&packs, "explore.surface", 5).is_empty(), "phrase search misses prose");
        let hits = query_terms(&packs, "explore.surface", 5);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].title, "Exploring signed-in states");
        assert!(memory_digest(&packs, &[], "explore.surface", 3000).contains("Exploring signed-in states"));
    }
}
