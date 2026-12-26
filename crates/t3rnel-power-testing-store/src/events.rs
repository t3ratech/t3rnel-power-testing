//! Append-only event log with transactional advisory locks, gapless per-run sequence numbers, and SHA-512 hash-chain links.

use crate::Store;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::Row;
use t3rnel_power_testing_core::*;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChainVerification {
    pub valid: bool,
    pub events_checked: u64,
    pub first_broken_seq: Option<i64>,
    pub reason: Option<String>,
}

pub async fn append(store: &Store, ev: &mut EventEnvelope) -> Result<EventEnvelope> {
    let mut tx = store.pool().begin().await?;

    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1::text))")
        .bind(ev.run_id.to_string())
        .execute(&mut *tx)
        .await?;

    let seq: (i64,) = sqlx::query_as(
        "INSERT INTO run_seq (run_id, last_seq) VALUES ($1, 1)
         ON CONFLICT (run_id) DO UPDATE SET last_seq = run_seq.last_seq + 1
         RETURNING last_seq",
    )
    .bind(ev.run_id)
    .fetch_one(&mut *tx)
    .await?;
    ev.seq = seq.0;

    let prev_hash: Option<(Option<String>,)> = sqlx::query_as(
        "SELECT hash_chain FROM events WHERE run_id=$1 AND seq < $2 ORDER BY seq DESC LIMIT 1",
    )
    .bind(ev.run_id)
    .bind(ev.seq)
    .fetch_optional(&mut *tx)
    .await?;
    let prev = prev_hash
        .and_then(|r| r.0)
        .unwrap_or_else(|| "genesis".to_string());
    let chain = ev.compute_chain_hash(&prev);
    ev.hash_chain = Some(chain.clone());

    sqlx::query(
        r#"INSERT INTO events (id, run_id, cycle, context_id, seq, kind, actor, causation_id,
                              correlation_id, ts_wall, ts_mono_ms, payload, artefacts, schema, hash_chain)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15)"#,
    )
    .bind(ev.id)
    .bind(ev.run_id)
    .bind(ev.cycle as i32)
    .bind(ev.context_id)
    .bind(ev.seq)
    .bind(ev.kind.as_str())
    .bind(serde_json::to_value(&ev.actor)?)
    .bind(ev.causation_id)
    .bind(&ev.correlation_id)
    .bind(ev.ts_wall)
    .bind(ev.ts_mono_ms as i64)
    .bind(&ev.payload)
    .bind(serde_json::to_value(&ev.artefacts)?)
    .bind(ev.schema as i32)
    .bind(chain)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(ev.clone())
}

pub async fn get_by_seq(
    store: &Store,
    run_id: RunId,
    seq: i64,
) -> Result<Option<EventEnvelope>> {
    let row = sqlx::query("SELECT * FROM events WHERE run_id=$1 AND seq=$2")
        .bind(run_id)
        .bind(seq)
        .fetch_optional(store.pool())
        .await?;
    row.as_ref().map(row_to_envelope).transpose()
}

pub async fn after(
    store: &Store,
    run_id: RunId,
    after_seq: i64,
    limit: i64,
    kinds: Option<&[EventKind]>,
    context_id: Option<ContextId>,
) -> Result<Vec<EventEnvelope>> {
    let kind_strs: Option<Vec<String>> =
        kinds.map(|ks| ks.iter().map(|k| k.as_str().to_string()).collect());
    let rows = sqlx::query(
        r#"SELECT * FROM events
           WHERE run_id=$1 AND seq>$2
             AND ($3::text[] IS NULL OR kind = ANY($3))
             AND ($4::uuid IS NULL OR context_id=$4)
           ORDER BY seq LIMIT $5"#,
    )
    .bind(run_id)
    .bind(after_seq)
    .bind(kind_strs)
    .bind(context_id)
    .bind(limit)
    .fetch_all(store.pool())
    .await?;
    rows.iter().map(row_to_envelope).collect()
}

pub async fn latest_seq(store: &Store, run_id: RunId) -> Result<i64> {
    let row: Option<(i64,)> =
        sqlx::query_as("SELECT last_seq FROM run_seq WHERE run_id=$1")
            .bind(run_id)
            .fetch_optional(store.pool())
            .await?;
    Ok(row.map(|r| r.0).unwrap_or(0))
}

pub async fn count_kind(
    store: &Store,
    run_id: RunId,
    kind: &EventKind,
    since_seq: i64,
) -> Result<u64> {
    let (n,): (i64,) = sqlx::query_as(
        "SELECT count(*) FROM events WHERE run_id=$1 AND kind=$2 AND seq>$3",
    )
    .bind(run_id)
    .bind(kind.as_str())
    .bind(since_seq)
    .fetch_one(store.pool())
    .await?;
    Ok(n as u64)
}

pub async fn by_agent(
    store: &Store,
    run_id: RunId,
    agent: AgentId,
    limit: i64,
) -> Result<Vec<EventEnvelope>> {
    let rows = sqlx::query(
        "SELECT * FROM events WHERE run_id=$1 AND actor->>'agent_instance'=$2 ORDER BY seq DESC LIMIT $3",
    )
    .bind(run_id)
    .bind(agent.to_string())
    .bind(limit)
    .fetch_all(store.pool())
    .await?;
    rows.iter().map(row_to_envelope).collect()
}

pub async fn verify_chain(store: &Store, run_id: RunId) -> Result<ChainVerification> {
    let mut after_seq = 0i64;
    let mut prev = "genesis".to_string();
    let mut expected_seq = 1i64;
    let mut checked = 0u64;

    loop {
        let batch = after(store, run_id, after_seq, 1000, None, None).await?;
        if batch.is_empty() {
            break;
        }
        for ev in &batch {
            checked += 1;
            if ev.seq != expected_seq {
                return Ok(ChainVerification {
                    valid: false,
                    events_checked: checked,
                    first_broken_seq: Some(ev.seq),
                    reason: Some(format!(
                        "sequence gap: expected {}, got {}",
                        expected_seq, ev.seq
                    )),
                });
            }
            let computed = ev.compute_chain_hash(&prev);
            match ev.hash_chain.as_deref() {
                Some(stored) if stored == computed => {
                    prev = computed;
                    expected_seq += 1;
                    after_seq = ev.seq;
                }
                Some(_) => {
                    return Ok(ChainVerification {
                        valid: false,
                        events_checked: checked,
                        first_broken_seq: Some(ev.seq),
                        reason: Some(format!("hash chain mismatch at seq {}", ev.seq)),
                    });
                }
                None => {
                    return Ok(ChainVerification {
                        valid: false,
                        events_checked: checked,
                        first_broken_seq: Some(ev.seq),
                        reason: Some(format!("missing hash_chain at seq {}", ev.seq)),
                    });
                }
            }
        }
    }

    Ok(ChainVerification {
        valid: true,
        events_checked: checked,
        first_broken_seq: None,
        reason: None,
    })
}

/// Verifies an in-order slice of events starting from `"genesis"`.
pub fn verify_envelopes_chain(events: &[EventEnvelope]) -> ChainVerification {
    let mut prev = "genesis".to_string();
    let mut checked = 0u64;
    for (expected_seq, ev) in (1i64..).zip(events.iter()) {
        checked += 1;
        if ev.seq != expected_seq {
            return ChainVerification {
                valid: false,
                events_checked: checked,
                first_broken_seq: Some(ev.seq),
                reason: Some(format!(
                    "sequence gap: expected {}, got {}",
                    expected_seq, ev.seq
                )),
            };
        }
        let computed = ev.compute_chain_hash(&prev);
        if ev.hash_chain.as_deref() != Some(computed.as_str()) {
            return ChainVerification {
                valid: false,
                events_checked: checked,
                first_broken_seq: Some(ev.seq),
                reason: Some(format!("hash chain mismatch at seq {}", ev.seq)),
            };
        }
        prev = computed;
    }
    ChainVerification {
        valid: true,
        events_checked: checked,
        first_broken_seq: None,
        reason: None,
    }
}

fn row_to_envelope(r: &sqlx::postgres::PgRow) -> Result<EventEnvelope> {
    let kind_str: String = r.get("kind");
    let fallback = EventKind::Other(kind_str.clone());
    let kind: EventKind = serde_json::from_value(Value::String(kind_str)).unwrap_or(fallback);
    Ok(EventEnvelope {
        id: r.get("id"),
        run_id: r.get("run_id"),
        cycle: r.get::<i32, _>("cycle") as u32,
        context_id: r.get("context_id"),
        seq: r.get("seq"),
        kind,
        actor: serde_json::from_value(r.get::<Value, _>("actor")).unwrap_or(EventActor {
            agent: AgentRole::Conductor,
            agent_instance: None,
            persona: None,
            surface: None,
        }),
        causation_id: r.get("causation_id"),
        correlation_id: r.get("correlation_id"),
        ts_wall: r.get("ts_wall"),
        ts_mono_ms: r.get::<i64, _>("ts_mono_ms") as u64,
        payload: r.get("payload"),
        artefacts: serde_json::from_value(r.get::<Value, _>("artefacts")).unwrap_or_default(),
        schema: r.get::<i32, _>("schema") as u32,
        hash_chain: r.try_get("hash_chain").ok(),
    })
}
