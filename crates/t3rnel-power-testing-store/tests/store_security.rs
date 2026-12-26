use chrono::Utc;
use t3rnel_power_testing_core::{AgentRole, EngineConfig, EventEnvelope, EventKind, RunId, validate_setting_write};
use t3rnel_power_testing_store::{self as store, DbBackendKind, DbConfig, Store};

#[test]
fn db_backend_rejects_memory_and_requires_database_url() {
    assert!(DbBackendKind::parse("memory").is_err());
    assert!(DbBackendKind::parse("in-memory").is_err());
    assert_eq!(DbBackendKind::parse("neon").unwrap(), DbBackendKind::Neon);
    assert_eq!(DbBackendKind::parse("postgres").unwrap(), DbBackendKind::Postgres);

    let rt = tokio::runtime::Runtime::new().unwrap();
    let cfg = DbConfig {
        backend: DbBackendKind::Auto,
        database_url: None,
        unpooled_url: None,
        pooled: None,
        max_connections: 4,
    };
    let err = rt.block_on(Store::connect_with_config(&cfg)).err().unwrap();
    assert!(err.to_string().contains("DATABASE_URL"));

    let mem_cfg = DbConfig {
        database_url: Some("memory://test".into()),
        ..cfg
    };
    assert!(rt.block_on(Store::connect_with_config(&mem_cfg)).is_err());
}

#[test]
fn settings_allowlist_blocks_paths_commands_and_secrets() {
    assert!(validate_setting_write("T3PT_MODEL_FAST", "gpt-4o-mini").is_ok());
    assert!(validate_setting_write("T3PT_BROWSER_DRIVER", "flutter-web").is_ok());
    assert!(validate_setting_write("T3PT_BROWSER_DRIVER", "evil-driver").is_err());
    assert!(validate_setting_write("OPENAI_API_KEY", "sk-test").is_err());
    assert!(validate_setting_write("T3PT_CHROME_BIN", "/tmp/evil").is_err());
    assert!(validate_setting_write("T3PT_MODEL_FAST", "gpt\nEVIL=1").is_err());
}

#[test]
fn event_chain_verifier_detects_tampering_and_gaps() {
    let run_id = RunId::new();
    let mut e1 = EventEnvelope::new(run_id, 1, EventKind::RunStarted, AgentRole::Conductor);
    e1.seq = 1;
    let h1 = e1.compute_chain_hash("genesis");
    e1.hash_chain = Some(h1.clone());

    let mut e2 = EventEnvelope::new(run_id, 1, EventKind::CycleStarted, AgentRole::Conductor);
    e2.seq = 2;
    let h2 = e2.compute_chain_hash(&h1);
    e2.hash_chain = Some(h2);

    assert!(store::events::verify_envelopes_chain(&[e1.clone(), e2.clone()]).valid);

    let mut tampered = e2.clone();
    tampered.payload = serde_json::json!({"tampered": true});
    let res = store::events::verify_envelopes_chain(&[e1.clone(), tampered]);
    assert!(!res.valid);
    assert_eq!(res.first_broken_seq, Some(2));

    let mut gapped = e2;
    gapped.seq = 3;
    let gap_res = store::events::verify_envelopes_chain(&[e1, gapped]);
    assert!(!gap_res.valid);
    assert_eq!(gap_res.first_broken_seq, Some(3));
}

#[test]
fn cron_schedule_computes_next_utc_fire_time() {
    let base = Utc::now();
    let next = store::schedules::compute_next_fire(Some("*/15 * * * *"), None, base).unwrap();
    assert!(next > base);
    assert!(store::schedules::compute_next_fire(Some("bad cron"), None, base).is_err());
    assert!(store::schedules::compute_next_fire(None, Some(0), base).is_err());
}

#[test]
fn db_config_reads_from_engine_config() {
    let ec = EngineConfig {
        database_url: Some("postgresql://user:pass@ep-demo-pooler.us-east-2.aws.neon.tech/db".into()),
        db_max_conns: 8,
        ..Default::default()
    };
    let dc = DbConfig::from_engine_config(&ec);
    assert_eq!(dc.database_url.as_deref(), ec.database_url.as_deref());
    assert_eq!(dc.max_connections, 8);
}

#[tokio::test]
async fn live_pg_advisory_lock_event_chain_and_baselines() {
    let Ok(url) = std::env::var("T3PT_TEST_DATABASE_URL").or_else(|_| std::env::var("DATABASE_URL"))
    else {
        return;
    };
    let st = Store::connect(&url).await.unwrap();
    let proj = store::projects::create(&st, "store-test-proj", "live", &store::ProjectConfig::default())
        .await
        .unwrap();
    let run = store::runs::create(
        &st,
        &store::NewRun {
            project_id: proj.id,
            name: "baseline-test".into(),
            max_cycles: 1,
            config: serde_json::json!({}),
        },
    )
    .await
    .unwrap();

    let mut handles = Vec::new();
    for i in 0..8u32 {
        let s = st.clone();
        let rid = run.id;
        handles.push(tokio::spawn(async move {
            let mut ev = EventEnvelope::new(rid, i, EventKind::MessageSent, AgentRole::Conductor);
            store::events::append(&s, &mut ev).await
        }));
    }
    for h in handles {
        h.await.unwrap().unwrap();
    }

    let check = store::events::verify_chain(&st, run.id).await.unwrap();
    assert!(check.valid, "chain verification failed: {:?}", check.reason);
    assert_eq!(check.events_checked, 8);

    let updated = store::projects::pin_baseline(&st, proj.id, Some(run.id))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(updated.baseline_run_id, Some(run.id));
}

/// Stopping a run stops its work: `claim_next` never hands out a task of a stopped run.
#[tokio::test]
async fn live_claim_next_skips_tasks_of_stopped_runs() {
    let Ok(url) = std::env::var("T3PT_TEST_DATABASE_URL").or_else(|_| std::env::var("DATABASE_URL"))
    else {
        return;
    };
    let st = Store::connect(&url).await.unwrap();
    let proj = store::projects::create(&st, "claim-test-proj", "live", &store::ProjectConfig::default())
        .await
        .unwrap();
    let agent = t3rnel_power_testing_core::AgentId::new();
    let mut tasks = Vec::new();
    for name in ["stopped-run", "live-run"] {
        let run = store::runs::create(
            &st,
            &store::NewRun {
                project_id: proj.id,
                name: name.into(),
                max_cycles: 1,
                config: serde_json::json!({}),
            },
        )
        .await
        .unwrap();
        let ctx = t3rnel_power_testing_core::ContextId::new();
        sqlx::query("INSERT INTO contexts (id, run_id, label) VALUES ($1, $2, 'test')")
            .bind(ctx)
            .bind(run.id)
            .execute(st.pool())
            .await
            .unwrap();
        let row = store::tasks::TaskRow {
            id: t3rnel_power_testing_core::TaskId::new(),
            context_id: ctx,
            agent_id: agent,
            run_id: run.id,
            cycle: 1,
            kind: "explore.surface".into(),
            state: "submitted".into(),
            payload: serde_json::json!({}),
            status_message: None,
            artifacts: serde_json::json!([]),
            history: serde_json::json!([]),
            idempotency_key: format!("claim-test-{}", run.id),
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        store::tasks::insert_idempotent(&st, &row).await.unwrap();
        tasks.push((run.id, row.id));
    }
    let (stopped_run, _) = tasks[0];
    let (_, live_task) = tasks[1];
    store::runs::set_state(&st, stopped_run, t3rnel_power_testing_core::RunState::Stopped, None)
        .await
        .unwrap();

    let claimed = store::tasks::claim_next(&st, Some(agent)).await.unwrap().expect("live task");
    assert_eq!(claimed.id, live_task, "the older task belongs to a stopped run");
    assert!(store::tasks::claim_next(&st, Some(agent)).await.unwrap().is_none());

    // a scenario test overtakes older exploratory work
    for kind in ["fuzz.target", "verify.claims"] {
        let row = store::tasks::TaskRow {
            id: t3rnel_power_testing_core::TaskId::new(),
            kind: kind.into(),
            state: "submitted".into(),
            idempotency_key: format!("claim-order-{kind}-{live_task}"),
            created_at: Utc::now(),
            updated_at: Utc::now(),
            ..claimed.clone()
        };
        store::tasks::insert_idempotent(&st, &row).await.unwrap();
    }
    for expected in ["verify.claims", "fuzz.target"] {
        let next = store::tasks::claim_next(&st, Some(agent)).await.unwrap().expect("queued task");
        assert_eq!(next.kind, expected);
    }
}

/// A task whose worker died is handed back to the queue; a live (touched) one is not,
/// and a task that keeps losing workers is failed rather than looping.
#[tokio::test]
async fn live_stale_working_tasks_are_requeued_then_failed() {
    let Ok(url) = std::env::var("T3PT_TEST_DATABASE_URL").or_else(|_| std::env::var("DATABASE_URL"))
    else {
        return;
    };
    let st = Store::connect(&url).await.unwrap();
    let proj = store::projects::create(&st, "stale-test-proj", "live", &store::ProjectConfig::default())
        .await
        .unwrap();
    let run = store::runs::create(
        &st,
        &store::NewRun { project_id: proj.id, name: "stale-run".into(), max_cycles: 1, config: serde_json::json!({}) },
    )
    .await
    .unwrap();
    let ctx = t3rnel_power_testing_core::ContextId::new();
    sqlx::query("INSERT INTO contexts (id, run_id, label) VALUES ($1, $2, 'test')")
        .bind(ctx)
        .bind(run.id)
        .execute(st.pool())
        .await
        .unwrap();
    let mut ids = Vec::new();
    for n in ["dead", "alive"] {
        let row = store::tasks::TaskRow {
            id: t3rnel_power_testing_core::TaskId::new(),
            context_id: ctx,
            agent_id: t3rnel_power_testing_core::AgentId::new(),
            run_id: run.id,
            cycle: 1,
            kind: "explore.surface".into(),
            state: "working".into(),
            payload: serde_json::json!({}),
            status_message: None,
            artifacts: serde_json::json!([]),
            history: serde_json::json!([]),
            idempotency_key: format!("stale-{n}-{}", run.id),
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        store::tasks::insert_idempotent(&st, &row).await.unwrap();
        ids.push(row.id);
    }
    let backdate = |id| {
        sqlx::query("UPDATE a2a_tasks SET state='working', updated_at=now() - interval '1 hour' WHERE id=$1").bind(id)
    };
    backdate(ids[0]).execute(st.pool()).await.unwrap();
    backdate(ids[1]).execute(st.pool()).await.unwrap();
    store::tasks::touch_working(&st, ids[1]).await.unwrap();

    // Stopping workers is routine (updates, builds): it never uses up a task's chances.
    for _ in 0..store::tasks::MAX_WORKER_LOSSES {
        store::tasks::hand_back(&st, ids[0]).await.unwrap();
        assert_eq!(task_state(&st, ids[0]).await, "submitted");
        backdate(ids[0]).execute(st.pool()).await.unwrap();
    }

    let (requeued, failed) = store::tasks::requeue_stale_working(&st, 300).await.unwrap();
    assert!(requeued >= 1 && failed == 0);
    assert_eq!(task_state(&st, ids[0]).await, "submitted");
    assert_eq!(task_state(&st, ids[1]).await, "working", "a touched task is alive");

    for _ in 1..store::tasks::MAX_WORKER_LOSSES {
        backdate(ids[0]).execute(st.pool()).await.unwrap();
        store::tasks::requeue_stale_working(&st, 300).await.unwrap();
    }
    assert_eq!(task_state(&st, ids[0]).await, "failed", "a task that keeps losing workers stops looping");
}

async fn task_state(st: &Store, id: t3rnel_power_testing_core::TaskId) -> String {
    store::tasks::get(st, id).await.unwrap().unwrap().state
}

/// A cycle-scoped key finds the run's task even from another context, which is how a
/// resumed cycle avoids planning its tasks twice.
#[tokio::test]
async fn live_find_in_run_matches_across_contexts() {
    let Ok(url) = std::env::var("T3PT_TEST_DATABASE_URL").or_else(|_| std::env::var("DATABASE_URL"))
    else {
        return;
    };
    let st = Store::connect(&url).await.unwrap();
    let proj = store::projects::create(&st, "find-test-proj", "live", &store::ProjectConfig::default())
        .await
        .unwrap();
    let run = store::runs::create(
        &st,
        &store::NewRun { project_id: proj.id, name: "find-run".into(), max_cycles: 1, config: serde_json::json!({}) },
    )
    .await
    .unwrap();
    let ctx = store::contexts::create(&st, run.id, Some("inspect")).await.unwrap();
    let row = store::tasks::TaskRow {
        id: t3rnel_power_testing_core::TaskId::new(),
        context_id: ctx,
        agent_id: t3rnel_power_testing_core::AgentId::new(),
        run_id: run.id,
        cycle: 2,
        kind: "inspect.state".into(),
        state: "submitted".into(),
        payload: serde_json::json!({}),
        status_message: None,
        artifacts: serde_json::json!([]),
        history: serde_json::json!([]),
        idempotency_key: "c2-inspect-x".into(),
        created_at: Utc::now(),
        updated_at: Utc::now(),
    };
    store::tasks::insert_idempotent(&st, &row).await.unwrap();
    let found = store::tasks::find_in_run(&st, run.id, "inspect.state", "c2-inspect-x").await.unwrap();
    assert_eq!(found.map(|t| t.id), Some(row.id));
    assert!(store::tasks::find_in_run(&st, run.id, "inspect.state", "c3-inspect-x").await.unwrap().is_none());
    assert!(store::tasks::find_in_run(&st, run.id, "explore.surface", "c2-inspect-x").await.unwrap().is_none());
}

/// Seeing a judged finding again adds its repro steps and keeps the verdict.
#[tokio::test]
async fn live_a_duplicate_sighting_keeps_the_judges_verdict() {
    let Ok(url) = std::env::var("T3PT_TEST_DATABASE_URL").or_else(|_| std::env::var("DATABASE_URL"))
    else {
        return;
    };
    use t3rnel_power_testing_core::{Finding, FindingId, FindingStatus, Severity};
    let st = Store::connect(&url).await.unwrap();
    let proj = store::projects::create(&st, "dup-test-proj", "live", &store::ProjectConfig::default())
        .await
        .unwrap();
    let run = store::runs::create(
        &st,
        &store::NewRun { project_id: proj.id, name: "dup-run".into(), max_cycles: 1, config: serde_json::json!({}) },
    )
    .await
    .unwrap();
    let f = Finding {
        id: FindingId::new(),
        project_id: proj.id,
        run_id: run.id,
        cycle: None,
        title: "Error envelope leaks internals".into(),
        description: "d".into(),
        severity: Severity::High,
        status: FindingStatus::Rejected,
        source: "red-team".into(),
        surface: None,
        state_fingerprint: None,
        repro: vec!["GET /a".into()],
        evidence: vec![],
        judge: None,
        flake: None,
        module: None,
        claim_ids: vec![],
        owner_hint: None,
        created_at: Utc::now(),
        updated_at: Utc::now(),
    };
    store::findings::upsert(&st, &f).await.unwrap();
    store::findings::record_occurrence(&st, f.id, &["GET /a".into(), "GET /b".into()], &[]).await.unwrap();
    let got = store::findings::get(&st, f.id).await.unwrap().unwrap();
    assert_eq!(got.status, FindingStatus::Rejected, "a rejected finding stays rejected");
    assert_eq!(got.severity, Severity::High);
    let mut repro = got.repro.clone();
    repro.sort();
    assert_eq!(repro, ["GET /a", "GET /b"]);

    // Seen after its fix it is open again, without the old verdict; the open one is found first.
    let judge = t3rnel_power_testing_core::JudgeVerdict {
        reproduced: true,
        confidence: 0.9,
        replay_run_id: None,
        notes: "seen".into(),
        judged_at: Utc::now(),
    };
    let fixed = Finding { id: FindingId::new(), title: "The total is wrong".into(), status: FindingStatus::Fixed, judge: Some(judge), ..f };
    store::findings::upsert(&st, &fixed).await.unwrap();
    assert_eq!(store::findings::find_duplicate(&st, proj.id, None, "The total is wrong").await.unwrap(), Some(fixed.id));
    assert!(store::findings::record_occurrence(&st, fixed.id, &["GET /b".into()], &[]).await.unwrap());
    let got = store::findings::get(&st, fixed.id).await.unwrap().unwrap();
    assert_eq!((got.status, got.judge.is_none()), (FindingStatus::Candidate, true));
    let steps = store::findings::events_after(&st, fixed.id, 0).await.unwrap();
    assert_eq!(steps.last().unwrap().status.as_deref(), Some("candidate"));
    assert!(steps.iter().any(|e| e.note.contains("Seen again")), "{steps:?}");
    assert!(!store::findings::record_occurrence(&st, fixed.id, &[], &[]).await.unwrap(), "it is open already");
    let newer = Finding { id: FindingId::new(), status: FindingStatus::Fixed, ..got };
    store::findings::upsert(&st, &newer).await.unwrap();
    assert_eq!(store::findings::find_duplicate(&st, proj.id, None, "The total is wrong").await.unwrap(), Some(fixed.id));

    // The tracker test sweeps every finding of this shared database.
    sqlx::query("DELETE FROM findings WHERE project_id=$1").bind(proj.id).execute(st.pool()).await.unwrap();
}

/// A closed finding hands its violated claims back to testing, whichever writer closed it.
#[tokio::test]
async fn live_closing_a_finding_sends_its_violated_claims_back_to_testing() {
    let Ok(url) = std::env::var("T3PT_TEST_DATABASE_URL").or_else(|_| std::env::var("DATABASE_URL"))
    else {
        return;
    };
    use t3rnel_power_testing_core::{
        Claim, ClaimId, ClaimSource, ClaimVerdict, Finding, FindingId, FindingStatus, Severity,
    };
    let st = Store::connect(&url).await.unwrap();
    let proj = store::projects::create(&st, "claim-release-proj", "live", &store::ProjectConfig::default())
        .await
        .unwrap();
    let run = store::runs::create(
        &st,
        &store::NewRun { project_id: proj.id, name: "release-run".into(), max_cycles: 1, config: serde_json::json!({}) },
    )
    .await
    .unwrap();

    let claim = async |text: &str, verdict: ClaimVerdict| {
        let source = ClaimSource::Operator { note: String::new() };
        let c = Claim::new(proj.id, text, source, None, vec![]);
        store::claims::upsert(&st, &c).await.unwrap();
        store::claims::set_verdict(&st, c.id, verdict, Some("seen"), &["obs-1".into()]).await.unwrap();
        c.id
    };
    let finding = async |title: &str, claim_ids: Vec<ClaimId>| {
        let f = Finding {
            id: FindingId::new(),
            project_id: proj.id,
            run_id: run.id,
            cycle: None,
            title: title.into(),
            description: "d".into(),
            severity: Severity::Low,
            status: FindingStatus::Confirmed,
            source: "actor".into(),
            surface: None,
            state_fingerprint: None,
            repro: vec![],
            evidence: vec![],
            judge: None,
            flake: None,
            module: None,
            claim_ids,
            owner_hint: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        store::findings::upsert(&st, &f).await.unwrap();
        f
    };
    let read = async |id: ClaimId| store::claims::get(&st, id).await.unwrap().unwrap();

    // Fixed through set_status: the violated claim is tested again, the verified one keeps its verdict.
    let broken = claim("the form saves", ClaimVerdict::Violated).await;
    let works = claim("the form opens", ClaimVerdict::Verified).await;
    let f = finding("The form does not save", vec![broken, works]).await;
    store::findings::set_status(&st, f.id, FindingStatus::Fixed).await.unwrap();
    let c = read(broken).await;
    assert_eq!(c.verdict, ClaimVerdict::NotYetTested);
    assert!(c.covered_by.is_empty());
    let reason = c.verdict_reason.unwrap();
    assert!(reason.contains(&f.id.to_string()) && reason.contains("fixed"), "{reason}");
    assert_eq!(read(works).await.verdict, ClaimVerdict::Verified);

    // Saying "fixed" again must not wipe what a later test found.
    store::claims::set_verdict(&st, broken, ClaimVerdict::Violated, Some("again"), &[]).await.unwrap();
    store::findings::set_status(&st, f.id, FindingStatus::Fixed).await.unwrap();
    assert_eq!(read(broken).await.verdict, ClaimVerdict::Violated);

    // Rejected through upsert, the API's and the Judge's way; another open finding holds the claim.
    let shared = claim("the list sorts", ClaimVerdict::Violated).await;
    let mut first = finding("Sorting is wrong", vec![shared]).await;
    let mut second = finding("The list is not sorted", vec![shared]).await;
    first.status = FindingStatus::Rejected;
    store::findings::upsert(&st, &first).await.unwrap();
    assert_eq!(read(shared).await.verdict, ClaimVerdict::Violated, "an open finding still names it");
    second.status = FindingStatus::Rejected;
    store::findings::upsert(&st, &second).await.unwrap();
    assert_eq!(read(shared).await.verdict, ClaimVerdict::NotYetTested);

    // A duplicate says the defect is real, so it resets nothing; it does not hold the claim open either.
    let twice = claim("the total adds up", ClaimVerdict::Violated).await;
    let original = finding("The total is wrong", vec![twice]).await;
    let copy = finding("Totals do not add up", vec![twice]).await;
    store::findings::set_status(&st, copy.id, FindingStatus::Duplicate).await.unwrap();
    assert_eq!(read(twice).await.verdict, ClaimVerdict::Violated);
    store::findings::set_status(&st, original.id, FindingStatus::Fixed).await.unwrap();
    assert_eq!(read(twice).await.verdict, ClaimVerdict::NotYetTested);

    // A claim that only the duplicate names is tested again as soon as it is marked.
    let alone = claim("the total has a currency", ClaimVerdict::Violated).await;
    let copy = finding("The currency is missing", vec![alone]).await;
    store::findings::set_status(&st, copy.id, FindingStatus::Duplicate).await.unwrap();
    assert_eq!(read(alone).await.verdict, ClaimVerdict::NotYetTested);

    // The migration does the same for duplicates marked before it, and spares what is still named by
    // an open finding or was verified. Running it again changes nothing.
    let left = claim("the total is in dollars", ClaimVerdict::Violated).await;
    let held = claim("the total is bold", ClaimVerdict::Violated).await;
    let fine = claim("the total is shown", ClaimVerdict::Verified).await;
    let open = finding("The total is not bold", vec![held]).await;
    let old = Finding { id: FindingId::new(), status: FindingStatus::Duplicate, claim_ids: vec![left, held, fine], ..open };
    store::findings::upsert(&st, &old).await.unwrap();
    let migration = include_str!("../migrations/0011_duplicates_release_claims.sql");
    for _ in 0..2 {
        sqlx::raw_sql(migration).execute(st.pool()).await.unwrap();
        assert_eq!(read(left).await.verdict, ClaimVerdict::NotYetTested);
        assert_eq!(read(held).await.verdict, ClaimVerdict::Violated, "an open finding still names it");
        assert_eq!(read(fine).await.verdict, ClaimVerdict::Verified);
    }

    // The claims of a repeated sighting follow the finding it repeats.
    let late = claim("the total shows cents", ClaimVerdict::Violated).await;
    let open = finding("Cents are missing", vec![]).await;
    store::findings::record_occurrence(&st, open.id, &[], &[late, late]).await.unwrap();
    store::findings::record_occurrence(&st, open.id, &[], &[late]).await.unwrap();
    assert_eq!(store::findings::get(&st, open.id).await.unwrap().unwrap().claim_ids, [late]);
    store::findings::set_status(&st, open.id, FindingStatus::Rejected).await.unwrap();
    assert_eq!(read(late).await.verdict, ClaimVerdict::NotYetTested);

    // The tracker test sweeps every finding of this shared database.
    sqlx::query("DELETE FROM findings WHERE project_id=$1").bind(proj.id).execute(st.pool()).await.unwrap();
}

/// A document is read when the Archivist has finished every part of it, and a long one goes out whole.
#[tokio::test]
async fn live_a_document_is_read_in_parts_until_the_archivist_finished_each() {
    let Ok(url) = std::env::var("T3PT_TEST_DATABASE_URL").or_else(|_| std::env::var("DATABASE_URL"))
    else {
        return;
    };
    use t3rnel_power_testing_core::{Claim, ClaimSource};
    let st = Store::connect(&url).await.unwrap();
    let proj = store::projects::create(&st, "parts-proj", "live", &store::ProjectConfig::default()).await.unwrap();
    let run = store::runs::create(
        &st,
        &store::NewRun { project_id: proj.id, name: "parts-run".into(), max_cycles: 1, config: serde_json::json!({}) },
    )
    .await
    .unwrap();
    let ctx = store::contexts::create(&st, run.id, Some("ingest")).await.unwrap();
    let doc = store::misc::upsert_document(&st, proj.id, "Spec", Some("spec"), None, "test", "sha-parts", 5, true)
        .await
        .unwrap();
    let spans: Vec<store::NewDocumentSpan> = (1..=5)
        .map(|n| store::NewDocumentSpan {
            span_id: format!("p{n}"),
            kind: "paragraph".into(),
            text: "x".repeat(5000),
            section: None,
            ordinal: n,
        })
        .collect();
    store::insert_document_spans(&st, doc, &spans).await.unwrap();
    // A claim that points to the document does not mean that anyone read it.
    let source = ClaimSource::Document { document_id: doc, span_id: "p1".into(), quote: "x".into() };
    let raw = Claim::new(proj.id, "The owner decided this in May.", source, None, vec![]);
    store::claims::upsert(&st, &raw).await.unwrap();

    let parts = async |run_id| {
        store::misc::unread_document_parts(&st, proj.id, run_id)
            .await
            .unwrap()
            .iter()
            .map(|p| (p.from, p.to))
            .collect::<Vec<_>>()
    };
    assert_eq!(parts(run.id).await, [(1, 2), (3, 4), (5, 5)]);

    let task = async |from: i32, to: i32, state: &str, stopped: &str| {
        let row = store::tasks::TaskRow {
            id: t3rnel_power_testing_core::TaskId::new(),
            context_id: ctx,
            agent_id: t3rnel_power_testing_core::AgentId::new(),
            run_id: run.id,
            cycle: 1,
            kind: "ingest.document".into(),
            state: state.into(),
            payload: serde_json::json!({"project_id": proj.id, "document_id": doc, "from": from, "to": to}),
            status_message: Some(serde_json::json!({"stopped": stopped})),
            artifacts: serde_json::json!([]),
            history: serde_json::json!([]),
            idempotency_key: format!("{from}-{to}-{state}-{}", run.id),
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        store::tasks::insert_idempotent(&st, &row).await.unwrap();
        store::tasks::transition(&st, row.id, state, row.status_message.clone(), None).await.unwrap();
    };
    task(1, 2, "completed", "finished").await;
    task(3, 4, "completed", "max_iterations").await;
    task(5, 5, "submitted", "").await;
    assert_eq!(parts(run.id).await, [(3, 4)], "a part that was cut off is read again, one in the queue is not");
    assert_eq!(parts(t3rnel_power_testing_core::RunId::new()).await, [(3, 4), (5, 5)], "a dead run's queue reads nothing");

    // The migration retires the sentences nobody tested, and the Archivist can bring one back.
    let migration = include_str!("../migrations/0010_archivist_reads_documents.sql");
    sqlx::raw_sql(migration).execute(st.pool()).await.unwrap();
    assert!(store::claims::for_project(&st, proj.id, None).await.unwrap().is_empty());
    assert_eq!(store::claims::rollup(&st, proj.id).await.unwrap(), serde_json::json!({"total": 0, "by_verdict": {}, "stale": 1}));
    assert_eq!(store::claims::insert_if_new(&st, &raw).await.unwrap(), (raw.id, true));
    assert_eq!(store::claims::for_project(&st, proj.id, None).await.unwrap().len(), 1);
    store::claims::set_verdict(&st, raw.id, t3rnel_power_testing_core::ClaimVerdict::Verified, None, &[]).await.unwrap();
    sqlx::raw_sql(migration).execute(st.pool()).await.unwrap();
    assert_eq!(store::claims::for_project(&st, proj.id, None).await.unwrap().len(), 1, "a tested one stays");
}

#[tokio::test]
async fn live_a_model_outage_keeps_its_beginning_until_a_model_answers() {
    let Ok(url) = std::env::var("T3PT_TEST_DATABASE_URL").or_else(|_| std::env::var("DATABASE_URL")) else {
        return;
    };
    let st = Store::connect(&url).await.unwrap();
    use store::model_outage::{clear, current, record};
    clear(&st).await.unwrap();
    assert_eq!(current(&st).await.unwrap(), None);
    record(&st, "a is rate limited").await.unwrap();
    let first = current(&st).await.unwrap().unwrap();
    record(&st, "a did not answer in 90 s").await.unwrap();
    let second = current(&st).await.unwrap().unwrap();
    assert_eq!((second.since, second.why.as_str()), (first.since, "a did not answer in 90 s"));
    assert!(second.last_try > first.last_try);
    assert!(store::settings::list(&st).await.unwrap().iter().all(|s| s.key != "models.outage"));
    clear(&st).await.unwrap();
    assert_eq!(current(&st).await.unwrap(), None);
}
