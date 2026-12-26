use t3rnel_power_testing_bus::{Bus, EventDedupCache};
use t3rnel_power_testing_core::{AgentRole, EventKind, RunId};
use t3rnel_power_testing_store::{self as store, Store};

#[test]
fn dedup_cache_evicts_oldest_without_wiping_recent() {
    let mut cache = EventDedupCache::new(3);
    let r = RunId::new();
    assert!(cache.insert_if_new((r, 1)));
    assert!(cache.insert_if_new((r, 2)));
    assert!(cache.insert_if_new((r, 3)));
    assert!(!cache.insert_if_new((r, 2)));
    assert!(cache.insert_if_new((r, 4)));
    assert_eq!(cache.len(), 3);
    // Oldest (seq 1) evicted, while recent seqs (2, 3, 4) stay retained
    assert!(!cache.insert_if_new((r, 2)));
    assert!(!cache.insert_if_new((r, 3)));
    assert!(!cache.insert_if_new((r, 4)));
    assert!(cache.insert_if_new((r, 1)));
}

#[tokio::test]
async fn bus_emits_gapless_seq_and_hash_chain() {
    let Ok(url) = std::env::var("T3PT_TEST_DATABASE_URL").or_else(|_| std::env::var("DATABASE_URL"))
    else {
        return;
    };
    let st = Store::connect(&url).await.unwrap();
    let proj = store::projects::create(&st, "bus-test", "test", &store::ProjectConfig::default())
        .await
        .unwrap();
    let run = store::runs::create(
        &st,
        &store::NewRun {
            project_id: proj.id,
            name: "bus-run".into(),
            max_cycles: 1,
            config: serde_json::json!({}),
        },
    )
    .await
    .unwrap();
    let bus = Bus::new(st);
    let mut rx = bus.subscribe();

    let e1 = bus
        .emit(
            run.id,
            1,
            EventKind::RunStarted,
            AgentRole::Conductor,
            serde_json::json!({ "phase": "start" }),
        )
        .await
        .unwrap();
    let e2 = bus
        .emit(
            run.id,
            1,
            EventKind::CycleStarted,
            AgentRole::Conductor,
            serde_json::json!({ "cycle": 1 }),
        )
        .await
        .unwrap();

    assert_eq!(e1.seq, 1);
    assert_eq!(e2.seq, 2);
    assert!(e1.hash_chain.is_some());
    assert!(e2.hash_chain.is_some());
    assert_ne!(e1.hash_chain, e2.hash_chain);

    let r1 = rx.recv().await.unwrap();
    let r2 = rx.recv().await.unwrap();
    assert_eq!(r1.seq, 1);
    assert_eq!(r2.seq, 2);

    let replayed = bus.replay(run.id, 0, 10, None, None).await.unwrap();
    assert_eq!(replayed.len(), 2);
}
