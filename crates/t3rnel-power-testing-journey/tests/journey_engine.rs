use chrono::Utc;
use std::collections::HashMap;
use std::sync::Arc;
use t3rnel_power_testing_core::*;
use t3rnel_power_testing_gateway::{
    CompiledPolicy, Gateway, GatewayHttpClient, GatewayPolicy, LockedSecretBroker,
};
use t3rnel_power_testing_journey::*;
use t3rnel_power_testing_store::{self as store, Store};
use tokio::sync::RwLock;

#[test]
fn dsl_parses_repeat_and_cleanup() {
    let md = r#"---
name: sample-flow
variant: regression
repeat: 3
steps:
  - id: wait-brief
    wait:
      ms: 5
  - id: check-evt
    event_assert:
      kind: run_started
      min_count: 1
cleanup:
  - id: clean-1
    cleanup:
      action: reset local state
---
# Sample Flow
"#;
    let ast = dsl::parse(md).unwrap();
    assert_eq!(ast.name, "sample-flow");
    assert_eq!(ast.repeat, 3);
    assert_eq!(ast.steps.len(), 2);
    assert_eq!(ast.cleanup.len(), 1);
}

#[test]
fn readonly_sql_validator_blocks_mutations_and_injection() {
    assert!(validate_readonly_sql("SELECT count(*) FROM orders WHERE status = 'delete'").is_ok());
    assert!(validate_readonly_sql("SELECT 1; DROP TABLE users").is_err());
    assert!(validate_readonly_sql("WITH x AS (DELETE FROM users RETURNING *) SELECT * FROM x").is_err());
    assert!(validate_readonly_sql("SELECT pg_sleep(10)").is_err());
    assert!(validate_readonly_sql("SELECT pg_read_file('/etc/passwd')").is_err());
    assert!(validate_readonly_sql("SELECT 1 -- comment").is_err());
    assert!(validate_readonly_sql("DELETE FROM orders").is_err());
    assert!(validate_readonly_sql("DO $$ BEGIN PERFORM 1; END $$").is_err());
}

#[tokio::test]
async fn witness_runner_rejects_per_step_database_url_override() {
    let st = Store::connect_lazy("postgres://127.0.0.1:1/unused").unwrap();
    let runner = StoreWitnessRunner::from_config(&EngineConfig::default(), st);
    let err = runner
        .db_assert(
            "orders",
            &serde_json::json!({
                "database_url": "postgres://attacker.example.com/db",
                "sql": "SELECT count(*) FROM orders"
            }),
        )
        .await
        .unwrap_err();
    assert!(err.contains("forbids per-step database_url"));
}

#[tokio::test]
async fn executor_runs_repeat_barriers_event_witness_and_cleanup() {
    let Ok(url) = std::env::var("T3PT_TEST_DATABASE_URL").or_else(|_| std::env::var("DATABASE_URL"))
    else {
        return;
    };
    let st = Store::connect(&url).await.unwrap();
    let proj = store::projects::create(&st, "journey-test", "test", &store::ProjectConfig::default())
        .await
        .unwrap();
    let run = store::runs::create(
        &st,
        &store::NewRun {
            project_id: proj.id,
            name: "journey-run".into(),
            max_cycles: 1,
            config: serde_json::json!({}),
        },
    )
    .await
    .unwrap();
    let ctx_id = store::contexts::create(&st, run.id, Some("journey-test"))
        .await
        .unwrap();

    let mut ev = EventEnvelope::new(run.id, 1, EventKind::RunStarted, AgentRole::Conductor);
    store::events::append(&st, &mut ev).await.unwrap();

    let journey = Journey {
        id: JourneyId::new(),
        project_id: proj.id,
        name: "witness-repeat-test".into(),
        claim_ids: vec![],
        personas: vec![],
        steps: vec![
            JourneyStep {
                id: "evt-check".into(),
                hop: HopKind::EventAssert {
                    event_kind: "run_started".into(),
                    min_count: Some(1),
                },
                assert_layers: vec![AssertLayer::Events],
                note: None,
            },
            JourneyStep {
                id: "wait-1".into(),
                hop: HopKind::Wait {
                    condition: WaitCondition::Duration { ms: 2 },
                },
                assert_layers: vec![],
                note: None,
            },
        ],
        variant: "happy".into(),
        repeat: 2,
        cleanup: vec![JourneyStep {
            id: "cln".into(),
            hop: HopKind::Cleanup {
                action: "noop reset".into(),
            },
            assert_layers: vec![],
            note: None,
        }],
        intent: None,
        created_at: Utc::now(),
        updated_at: Utc::now(),
    };

    let policy = CompiledPolicy::compile(GatewayPolicy::baseline(vec![], vec![]));
    let gw = Arc::new(Gateway::new(policy, Arc::new(LockedSecretBroker)));
    let deps = ExecutorDeps {
        http: GatewayHttpClient::new(gw, EnvironmentTag::Local),
        env: EnvironmentTag::Local,
        base_url: None,
        drivers: Arc::new(RwLock::new(HashMap::new())),
        actor: None,
        checks: Some(Arc::new(StoreCheckRunner {
            store: st.clone(),
            run_id: run.id,
        })),
        witness: Some(Arc::new(StoreWitnessRunner::from_env(st.clone()))),
        journey_lookup: None,
    };

    let ctx = RunCtx::new(run.id, ctx_id, 1);
    let res = execute(&journey, &deps, &ctx).await.unwrap();
    assert!(res.verified, "journey failed: {:?}", res.failure);
    // 2 steps * repeat(2) + 1 cleanup * repeat(2) = 6 recorded steps
    assert_eq!(res.trace.steps.len(), 6);
}
