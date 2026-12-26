//! Release gate evaluations repository.

use crate::Store;
use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use t3rnel_power_testing_core::*;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct GateRow {
    pub id: Uuid,
    pub run_id: RunId,
    pub cycle: i32,
    pub passed: bool,
    pub reasons: Value,
    pub metrics: Value,
    pub created_at: DateTime<Utc>,
}

pub async fn insert(
    store: &Store,
    run_id: RunId,
    cycle: u32,
    passed: bool,
    reasons: &Value,
    metrics: &Value,
) -> Result<GateRow> {
    let id = Uuid::now_v7();
    Ok(sqlx::query_as::<_, GateRow>(
        r#"INSERT INTO gate_evaluations (id, run_id, cycle, passed, reasons, metrics)
           VALUES ($1,$2,$3,$4,$5,$6)
           RETURNING *"#,
    )
    .bind(id)
    .bind(run_id)
    .bind(cycle as i32)
    .bind(passed)
    .bind(reasons)
    .bind(metrics)
    .fetch_one(store.pool())
    .await?)
}

pub async fn latest_for_run(store: &Store, run_id: RunId) -> Result<Option<GateRow>> {
    Ok(sqlx::query_as::<_, GateRow>(
        "SELECT * FROM gate_evaluations WHERE run_id=$1 ORDER BY cycle DESC, created_at DESC LIMIT 1",
    )
    .bind(run_id)
    .fetch_optional(store.pool())
    .await?)
}
