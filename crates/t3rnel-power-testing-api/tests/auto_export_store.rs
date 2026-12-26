//! The auto-export sweep against a real Postgres (skipped when no test database URL is set).
//! Unit tests of the pure helpers cannot see a store that refuses the engine's own keys; this one can.

use async_trait::async_trait;
use chrono::Utc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use t3rnel_power_testing_api::auto_export::{marker_key, sweep_with};
use t3rnel_power_testing_bugzoo::{
    TrackerConnector, TrackerFinding, TrackerLink, TrackerState,
};
use t3rnel_power_testing_core::*;
use t3rnel_power_testing_store::{self as store, ProjectConfig, Store};

struct Fake {
    calls: Arc<AtomicUsize>,
    moves: Arc<Mutex<Vec<TrackerState>>>,
    comments: Arc<Mutex<Vec<String>>>,
    filed: Arc<Mutex<Vec<TrackerFinding>>>,
    fail: bool,
}

#[async_trait]
impl TrackerConnector for Fake {
    fn tracker_name(&self) -> &str {
        "fake"
    }
    async fn create(&self, f: &TrackerFinding) -> anyhow::Result<TrackerLink> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.fail {
            anyhow::bail!("tracker down");
        }
        self.filed.lock().unwrap().push(f.clone());
        Ok(TrackerLink {
            finding_id: f.id.clone(),
            tracker: "fake".into(),
            external_id: "EXT-1".into(),
            url: Some("https://tracker.example/EXT-1".into()),
            synced_at: 1,
        })
    }
    async fn comment(&self, _: &TrackerLink, _: &str, text: &str, at: i64) -> anyhow::Result<()> {
        assert!((Utc::now().timestamp() - at).abs() < 60, "a step carries the time it happened");
        self.comments.lock().unwrap().push(text.into());
        Ok(())
    }
    async fn transition(&self, link: &TrackerLink, state: TrackerState) -> anyhow::Result<()> {
        assert_eq!(link.external_id, "EXT-1");
        self.moves.lock().unwrap().push(state);
        Ok(())
    }
    async fn read_state(&self, _: &TrackerLink) -> anyhow::Result<TrackerState> {
        Ok(TrackerState::Open)
    }
}

fn finding(project_id: ProjectId, status: FindingStatus) -> Finding {
    Finding {
        id: FindingId::new(),
        project_id,
        run_id: RunId::new(),
        cycle: Some(1),
        title: "Checkout button does nothing".into(),
        description: "desc".into(),
        severity: Severity::High,
        status,
        source: "API-004".into(),
        surface: None,
        state_fingerprint: None,
        repro: vec!["open /checkout".into()],
        evidence: vec![],
        judge: None,
        flake: None,
        module: None,
        claim_ids: vec![],
        owner_hint: None,
        created_at: Utc::now(),
        updated_at: Utc::now(),
    }
}

#[tokio::test]
async fn a_finding_is_filed_as_seen_and_each_later_step_follows_it() {
    let Ok(url) = std::env::var("T3PT_TEST_DATABASE_URL").or_else(|_| std::env::var("DATABASE_URL"))
    else {
        return;
    };
    // A sweep sends every finding in the database, so findings of other tests would be counted too.
    let shared = Store::connect(&url).await.unwrap();
    let name = format!("t3pt_auto_export_{}", RunId::new().to_string().replace('-', ""));
    sqlx::raw_sql(&format!("CREATE DATABASE {name}")).execute(shared.pool()).await.unwrap();
    let (server, _) = url.split_once('?').unwrap_or((&url, "")).0.rsplit_once('/').unwrap();
    let st: Store = Store::connect(&format!("{server}/{name}")).await.unwrap();
    let proj = store::projects::create(&st, "auto-export-test", "live", &ProjectConfig::default())
        .await
        .unwrap();
    let bug = finding(proj.id, FindingStatus::Candidate);
    store::findings::upsert(&st, &bug).await.unwrap();

    // The integration list is engine state: writable by the engine, refused to the settings API.
    let list = r#"[{"name":"zoho","kind":"t3c","platform":"zoho-projects"}]"#;
    store::settings::set_state(&st, "integrations.list", list).await.unwrap();
    assert!(store::settings::set(&st, "integrations.list", list).await.is_err());
    assert!(store::settings::set_state(&st, "T3PT_PROJECT", "x").await.is_err());
    let listed = store::settings::list(&st).await.unwrap();
    assert!(listed.iter().all(|r| !r.key.starts_with("integrations.exported")
        && r.key != "integrations.list"));

    let calls = Arc::new(AtomicUsize::new(0));
    let moves = Arc::new(Mutex::new(Vec::new()));
    let comments = Arc::new(Mutex::new(Vec::new()));
    let filed = Arc::new(Mutex::new(Vec::new()));
    let sweep = |fail: bool| {
        let (st, calls, moves, comments, filed) =
            (st.clone(), calls.clone(), moves.clone(), comments.clone(), filed.clone());
        async move {
            sweep_with(&st, |_| {
                Some(Box::new(Fake {
                    calls: calls.clone(),
                    moves: moves.clone(),
                    comments: comments.clone(),
                    filed: filed.clone(),
                    fail,
                }))
            })
            .await
            .unwrap()
        }
    };

    // A failing tracker leaves the finding unmarked, so the next sweep tries again.
    let marker = marker_key("zoho-projects", &bug.id.to_string());
    let report = sweep(true).await;
    assert_eq!((report.exported, report.failed), (0, 1));
    assert!(store::settings::get_state(&st, &marker).await.unwrap().is_none());

    // It is filed before anyone has judged it, in its own words, once.
    assert_eq!(sweep(false).await.exported, 1);
    {
        let filed = filed.lock().unwrap();
        assert_eq!(filed[0].title, bug.title);
        assert!(filed[0].description.starts_with("desc\n\nHow to see it:\n1. open /checkout"), "{}", filed[0].description);
    }
    let before = calls.load(Ordering::SeqCst);
    assert_eq!(sweep(false).await, Default::default());
    assert_eq!(calls.load(Ordering::SeqCst), before, "a filed finding is never sent again");

    // Two steps between sweeps both arrive, the note before the change it explains.
    store::findings::set_status(&st, bug.id, FindingStatus::Confirmed).await.unwrap();
    store::findings::add_note(&st, bug.id, "The handler was never attached.").await.unwrap();
    store::findings::set_status(&st, bug.id, FindingStatus::Fixed).await.unwrap();
    store::findings::set_status(&st, bug.id, FindingStatus::Fixed).await.unwrap();
    let report = sweep(false).await;
    assert_eq!((report.commented, report.moved, report.failed), (3, 1, 0));
    store::findings::set_status(&st, bug.id, FindingStatus::Candidate).await.unwrap();
    assert_eq!(sweep(false).await.moved, 1);
    assert_eq!(*moves.lock().unwrap(), vec![TrackerState::Done, TrackerState::Reopened]);
    let said: Vec<String> =
        comments.lock().unwrap().iter().map(|c| c.split_once('\n').unwrap().1.to_string()).collect();
    assert_eq!(said, ["Confirmed.", "The handler was never attached.", "Fixed.", "Open again."]);

    // A verdict travels with the reason the Judge gave, and an entry filed by the older export,
    // whose marker has no event, gets the steps it missed.
    let mut judged = finding(proj.id, FindingStatus::Rejected);
    judged.judge = Some(JudgeVerdict {
        reproduced: false,
        confidence: 1.0,
        replay_run_id: None,
        notes: "It answers 404 as documented.".into(),
        judged_at: Utc::now(),
    });
    store::findings::upsert(&st, &judged).await.unwrap();
    let old = r#"{"external_id":"EXT-1","closed":true,"synced_at":1}"#;
    store::settings::set_state(&st, &marker_key("zoho-projects", &judged.id.to_string()), old).await.unwrap();
    let report = sweep(false).await;
    assert_eq!((report.exported, report.commented, report.moved), (0, 1, 0));
    assert!(comments.lock().unwrap().last().unwrap().ends_with("Closed: not a bug.\n\nIt answers 404 as documented."));
    assert_eq!(sweep(false).await, Default::default());

    st.pool().close().await;
    sqlx::raw_sql(&format!("DROP DATABASE {name} WITH (FORCE)")).execute(shared.pool()).await.unwrap();
}
