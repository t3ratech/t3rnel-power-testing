//! Lorekeeper: mines structured reusable lessons from confirmed/flaky findings and run traces.

use crate::experience::{render_experience, ExperienceMeta};
use serde::{Deserialize, Serialize};
use t3rnel_power_testing_core::{Finding, FindingStatus, RunId, VerifiedTrace};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MinedLesson {
    pub title: String,
    pub body_markdown: String,
    pub tags: Vec<String>,
    pub confidence: f32,
    pub outcome: String,
    pub source_finding_id: Option<String>,
}

/// Distills confirmed and flaky findings plus trace failures into structured Experience lessons.
pub fn mine_from_run(
    run_id: RunId,
    findings: &[Finding],
    trace: Option<&VerifiedTrace>,
) -> Vec<MinedLesson> {
    let mut lessons = Vec::new();

    for f in findings {
        if !matches!(
            f.status,
            FindingStatus::Confirmed | FindingStatus::Flaky | FindingStatus::Reproduced
        ) {
            continue;
        }
        let outcome = if f.status == FindingStatus::Flaky {
            "flaky".to_string()
        } else {
            "finding_confirmed".to_string()
        };
        let mut tags = vec![f.severity.as_str().to_string(), f.source.clone()];
        if let Some(m) = &f.module {
            tags.push(m.clone());
        }
        let meta = ExperienceMeta {
            task_kind: "finding_triage".into(),
            surface_kind: f.surface.map(|s| s.to_string()),
            tags: tags.clone(),
            outcome: outcome.clone(),
            confidence: match f.status {
                FindingStatus::Confirmed => 0.9,
                FindingStatus::Reproduced => 0.78,
                FindingStatus::Flaky => 0.65,
                _ => 0.5,
            },
            run_id: Some(run_id.to_string()),
            author: Some("lorekeeper".into()),
            supersedes: None,
        };
        let evidence: Vec<String> = f
            .evidence
            .iter()
            .map(|e| format!("{}:{}", e.role, &e.sha512[..e.sha512.len().min(12)]))
            .collect();
        let repro_text = if f.repro.is_empty() {
            "Captured via automated surface probe".to_string()
        } else {
            f.repro.join(" -> ")
        };
        let guidance = match f.status {
            FindingStatus::Flaky => format!(
                "Re-verify {} with stabilized wait barriers and deterministic seed state before gate promotion.",
                f.source
            ),
            _ => format!(
                "Assert invariant for '{}' across impacted surface journeys on future runs.",
                f.title
            ),
        };
        let body_markdown = render_experience(
            &meta,
            &f.description,
            &repro_text,
            &outcome,
            &format!("{} ({}) detected via {}", f.title, f.severity.as_str(), f.source),
            &guidance,
            &evidence,
        );
        lessons.push(MinedLesson {
            title: format!("Lesson: {}", f.title),
            body_markdown,
            tags,
            confidence: meta.confidence,
            outcome,
            source_finding_id: Some(f.id.to_string()),
        });
    }

    if let Some(t) = trace {
        if !t.verified {
            let meta = ExperienceMeta {
                task_kind: "drive_journey".into(),
                surface_kind: None,
                tags: vec!["journey".into(), "regression".into()],
                outcome: "trace_failed".into(),
                confidence: 0.8,
                run_id: Some(run_id.to_string()),
                author: Some("lorekeeper".into()),
                supersedes: None,
            };
            let fail_msg = t
                .failure
                .as_deref()
                .unwrap_or("journey assertion failed without diagnostic message");
            let body_markdown = render_experience(
                &meta,
                &format!("Journey execution context {}", t.context_id),
                &format!("Executed {} journey steps", t.steps.len()),
                "trace_failed",
                fail_msg,
                "Verify upstream witness probes and cleanup idempotency before retrying journey.",
                &t.observations.iter().map(|o| o.to_string()).collect::<Vec<_>>(),
            );
            lessons.push(MinedLesson {
                title: "Lesson: Journey trace failure pattern".into(),
                body_markdown,
                tags: meta.tags,
                confidence: meta.confidence,
                outcome: "trace_failed".into(),
                source_finding_id: None,
            });
        }
    }

    lessons
}
