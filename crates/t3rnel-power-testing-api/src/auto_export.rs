//! Every finding goes to the team's tracker the moment it is recorded, through T3rnel Connectors (`t3c`).
//!
//! Every minute the server sends each new finding to every configured `t3c` integration
//! (`integrations.list`, kind `t3c`) as it was first written, before anyone judged or fixed it. What
//! happens next follows from its history (`finding_events`): each step becomes a comment, and the
//! entry is closed or reopened when the status calls for it. The tracker so shows the whole story,
//! including the findings that turned out not to be bugs and why.
//!
//! Safe to repeat: the finding id and the event id are the keys in `t3c`, and the setting
//! `integrations.exported.<platform>.<finding id>` holds how far that finding was sent. A failure
//! leaves it behind, so the next sweep goes on from there. The kill switch is the setting
//! `integrations.auto_export` set to `off`.

use anyhow::Result;
use std::time::Duration;
use t3rnel_power_testing_bugzoo::{T3cTracker, TrackerConnector, TrackerFinding, TrackerLink, TrackerState};
use t3rnel_power_testing_core::{Finding, FindingStatus};
use t3rnel_power_testing_store::{self as store, findings::FindingEvent, Store};

use crate::integrations::IntegrationEntry;

const LIST_KEY: &str = "integrations.list";
const SWITCH_KEY: &str = "integrations.auto_export";
const SWEEP_EVERY: Duration = Duration::from_secs(60);
/// Requests sent per sweep. Zoho shuts a client that makes too many calls out for half an hour.
const REQUESTS_PER_SWEEP: usize = 15;
/// A tracker that refuses this many findings in one sweep is left alone until the next.
const FAILURES_PER_SWEEP: usize = 5;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct SweepReport {
    /// Findings `t3c` accepted this sweep.
    pub exported: usize,
    /// Steps added to entries as comments this sweep.
    pub commented: usize,
    /// Entries closed or reopened this sweep.
    pub moved: usize,
    /// Findings `t3c` refused or could not be reached for; retried next sweep.
    pub failed: usize,
    /// Why nothing was attempted: `off`, `no integration`, or `t3c not installed`.
    pub idle_reason: Option<&'static str>,
}

/// Whether a finding with this status is settled, so its entry should be closed.
pub fn is_settled(status: FindingStatus) -> bool {
    match status {
        FindingStatus::Candidate | FindingStatus::Reproduced | FindingStatus::Confirmed | FindingStatus::Flaky => false,
        FindingStatus::Fixed | FindingStatus::Rejected | FindingStatus::Duplicate | FindingStatus::Waived => true,
    }
}

/// Notes from a replay can run to pages; the finding itself keeps the full text.
const NOTE_LIMIT: usize = 4000;

/// A step of a finding's history as the comment a person reads.
pub fn step_text(event: &FindingEvent) -> String {
    let what = match event.status.as_deref().and_then(FindingStatus::parse) {
        Some(FindingStatus::Candidate) => "Open again.",
        Some(FindingStatus::Reproduced) => "Reproduced on a second run.",
        Some(FindingStatus::Confirmed) => "Confirmed.",
        Some(FindingStatus::Flaky) => "Does not happen every time.",
        Some(FindingStatus::Fixed) => "Fixed.",
        Some(FindingStatus::Rejected) => "Closed: not a bug.",
        Some(FindingStatus::Duplicate) => "Closed: a duplicate.",
        Some(FindingStatus::Waived) => "Closed: accepted as it is.",
        None => "",
    };
    let note: String = event.note.trim().chars().take(NOTE_LIMIT).collect();
    let gap = if what.is_empty() || note.is_empty() { "" } else { "\n\n" };
    format!("{} UTC\n{what}{gap}{note}", event.at.format("%Y-%m-%d %H:%M"))
}

/// Sends what the tracker does not have yet of one finding.
async fn send(
    db: &Store,
    connector: &dyn TrackerConnector,
    platform: &str,
    finding: &Finding,
    report: &mut SweepReport,
) -> Result<()> {
    let marker = marker_key(platform, &finding.id.to_string());
    let kept = store::settings::get_state(db, &marker).await?;
    let mut note: serde_json::Value = kept.as_deref().map(serde_json::from_str).transpose()?.unwrap_or_default();
    let known = note["external_id"].as_str().filter(|id| *id != "pending").map(str::to_owned);
    let link = match known {
        Some(external_id) => TrackerLink {
            finding_id: finding.id.to_string(),
            tracker: connector.tracker_name().to_owned(),
            external_id,
            url: None,
            synced_at: 0,
        },
        // New, or only queued last time: asking again with the same key gives its number.
        None => {
            let link = connector.create(&tracker_finding(finding)).await?;
            if kept.is_none() {
                report.exported += 1;
            }
            let filed = link.external_id != "pending";
            note = serde_json::json!({
                "external_id": link.external_id,
                "url": link.url,
                "synced_at": link.synced_at,
                "event": filed.then_some(0),
            });
            store::settings::set_state(db, &marker, &note.to_string()).await?;
            if !filed {
                return Ok(());
            }
            link
        }
    };
    for event in store::findings::events_after(db, finding.id, note["event"].as_i64().unwrap_or(0)).await? {
        // The entry is moved before its last step is marked as sent, so a failed move is tried again.
        connector.comment(&link, &event.id.to_string(), &step_text(&event), event.at.timestamp()).await?;
        report.commented += 1;
        let closed = note["closed"].as_bool().unwrap_or(false);
        if let Some(status) = event.status.as_deref().and_then(FindingStatus::parse) {
            let settled = is_settled(status);
            if settled != closed {
                connector.transition(&link, if settled { TrackerState::Done } else { TrackerState::Reopened }).await?;
                report.moved += 1;
                note["closed"] = settled.into();
            }
        }
        note["event"] = event.id.into();
        store::settings::set_state(db, &marker, &note.to_string()).await?;
    }
    Ok(())
}

/// The settings key that records "this finding is already in that platform".
pub fn marker_key(platform: &str, finding_id: &str) -> String {
    format!("integrations.exported.{platform}.{finding_id}")
}

/// The payload `t3c` receives. Redaction happens again inside `T3cTracker::create`, which is the
/// last step before anything leaves the engine.
pub fn tracker_finding(f: &Finding) -> TrackerFinding {
    TrackerFinding {
        id: f.id.to_string(),
        title: f.title.clone(),
        severity: f.severity.as_str().to_string(),
        description: {
            let mut text = f.description.trim().to_string();
            if !f.repro.is_empty() {
                text.push_str("\n\nHow to see it:");
                for (n, step) in f.repro.iter().enumerate() {
                    text.push_str(&format!("\n{}. {step}", n + 1));
                }
            }
            text.push_str(&format!("\n\nFound {} UTC by {}", f.created_at.format("%Y-%m-%d %H:%M"), f.source));
            text
        },
        repro: f.repro.clone(),
        found_at: f.created_at.timestamp(),
    }
}

/// The distinct `t3c` platforms the operator configured.
pub fn t3c_platforms(entries: &[IntegrationEntry]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for e in entries.iter().filter(|e| e.kind == "t3c") {
        if !out.contains(&e.platform) {
            out.push(e.platform.clone());
        }
    }
    out
}

/// One sweep over every project. `make` builds the connector for a platform (the server passes
/// `T3cTracker`; tests pass a fake), returning `None` when it is not installed.
pub async fn sweep_with<F>(db: &Store, make: F) -> Result<SweepReport>
where
    F: Fn(&str) -> Option<Box<dyn TrackerConnector>>,
{
    let mut report = SweepReport::default();
    if store::settings::get(db, SWITCH_KEY).await?.as_deref() == Some("off") {
        report.idle_reason = Some("off");
        return Ok(report);
    }
    let entries: Vec<IntegrationEntry> = store::settings::get_state(db, LIST_KEY)
        .await?
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let platforms = t3c_platforms(&entries);
    if platforms.is_empty() {
        report.idle_reason = Some("no integration");
        return Ok(report);
    }
    let connectors: Vec<(String, Box<dyn TrackerConnector>)> = platforms
        .into_iter()
        .filter_map(|p| make(&p).map(|c| (p, c)))
        .collect();
    if connectors.is_empty() {
        report.idle_reason = Some("t3c not installed");
        return Ok(report);
    }

    for (platform, connector) in &connectors {
        for finding in store::findings::behind(db, &marker_key(platform, ""), 100).await? {
            if report.exported + report.commented + report.moved >= REQUESTS_PER_SWEEP || report.failed >= FAILURES_PER_SWEEP {
                break;
            }
            if let Err(e) = send(db, connector.as_ref(), platform, &finding, &mut report).await {
                report.failed += 1;
                tracing::warn!(finding = %finding.id, %platform, "the tracker entry is behind, will retry: {e:#}");
            }
        }
    }
    Ok(report)
}

/// The sweep the server runs: real `T3cTracker`s.
pub async fn sweep_once(db: &Store) -> Result<SweepReport> {
    sweep_with(db, |platform| {
        let t = T3cTracker::new(platform);
        t.is_installed().then(|| Box::new(t) as Box<dyn TrackerConnector>)
    })
    .await
}

/// Start the periodic sweep; it stops when `shutdown` turns true.
pub fn spawn(db: Store, mut shutdown: tokio::sync::watch::Receiver<bool>) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            match sweep_once(&db).await {
                Ok(r) if r.exported + r.commented + r.moved + r.failed > 0 => {
                    tracing::info!(exported = r.exported, commented = r.commented, moved = r.moved, failed = r.failed, "t3c auto-export sweep");
                }
                Ok(_) => {}
                Err(e) => tracing::warn!("t3c auto-export sweep failed: {e:#}"),
            }
            tokio::select! {
                _ = tokio::time::sleep(SWEEP_EVERY) => {}
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() {
                        return;
                    }
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_reads_as_a_dated_sentence_with_its_note() {
        let at = chrono::DateTime::parse_from_rfc3339("2026-12-23T05:12:15Z").unwrap().into();
        let event = |status: Option<&str>, note: &str| FindingEvent { id: 1, status: status.map(Into::into), note: note.into(), at };
        assert_eq!(step_text(&event(Some("fixed"), "")), "2026-12-23 05:12 UTC\nFixed.");
        assert_eq!(step_text(&event(Some("rejected"), "It answers 404.")), "2026-12-23 05:12 UTC\nClosed: not a bug.\n\nIt answers 404.");
        assert_eq!(step_text(&event(None, "Released.")), "2026-12-23 05:12 UTC\nReleased.");
        assert!(step_text(&event(None, &"é".repeat(9000))).chars().count() < NOTE_LIMIT + 30);
    }

    #[test]
    fn the_marker_is_per_platform_and_per_finding() {
        assert_eq!(marker_key("zoho-projects", "f1"), "integrations.exported.zoho-projects.f1");
        assert_ne!(marker_key("zoho-projects", "f1"), marker_key("zoho-projects", "f2"));
        assert_ne!(marker_key("zoho-projects", "f1"), marker_key("jira", "f1"));
    }

    #[test]
    fn only_t3c_integrations_count_and_platforms_are_distinct() {
        let e = |name: &str, kind: &str, platform: &str| IntegrationEntry {
            name: name.into(),
            kind: kind.into(),
            platform: platform.into(),
        };
        let list = vec![
            e("a", "t3c", "zoho-projects"),
            e("b", "t3c", "zoho-projects"),
            e("c", "t3c", "zoho-crm"),
            e("d", "webhook", "elsewhere"),
        ];
        assert_eq!(t3c_platforms(&list), ["zoho-projects", "zoho-crm"]);
        assert!(t3c_platforms(&[]).is_empty());
    }
}
