//! Squad context registry backing A2A contextId foreign keys.

use crate::Store;
use anyhow::Result;
use chrono::{DateTime, Utc};
use serde_json::Value;
use t3rnel_power_testing_core::*;

#[derive(Debug, Clone, serde::Serialize, sqlx::FromRow)]
pub struct ContextRow {
    pub id: ContextId,
    pub run_id: RunId,
    pub label: Option<String>,
    pub state: Value,
    pub created_at: DateTime<Utc>,
}

pub async fn create(store: &Store, run_id: RunId, label: Option<&str>) -> Result<ContextId> {
    let id = ContextId::new();
    sqlx::query("INSERT INTO contexts (id, run_id, label) VALUES ($1,$2,$3)")
        .bind(id)
        .bind(run_id)
        .bind(label)
        .execute(store.pool())
        .await?;
    Ok(id)
}

pub async fn get(store: &Store, id: ContextId) -> Result<Option<ContextRow>> {
    Ok(
        sqlx::query_as::<_, ContextRow>("SELECT * FROM contexts WHERE id=$1")
            .bind(id)
            .fetch_optional(store.pool())
            .await?,
    )
}

pub async fn for_run(store: &Store, run_id: RunId) -> Result<Vec<ContextRow>> {
    Ok(sqlx::query_as::<_, ContextRow>(
        "SELECT * FROM contexts WHERE run_id=$1 ORDER BY created_at",
    )
    .bind(run_id)
    .fetch_all(store.pool())
    .await?)
}
