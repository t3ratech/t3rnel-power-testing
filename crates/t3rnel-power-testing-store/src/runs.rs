//! Runs & cycles repository.

use crate::Store;
use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use t3rnel_power_testing_core::*;

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct RunRow {
    pub id: RunId,
    pub project_id: ProjectId,
    pub name: String,
    pub state: String,
    pub cycle: i32,
    pub max_cycles: i32,
    pub config: Value,
    pub is_baseline: bool,
    pub started_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl RunRow {
    pub fn state_enum(&self) -> RunState {
        serde_json::from_value(Value::String(self.state.clone())).unwrap_or(RunState::Draft)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewRun {
    pub project_id: ProjectId,
    pub name: String,
    pub max_cycles: u32,
    pub config: Value,
}

pub async fn create(store: &Store, new: &NewRun) -> Result<RunRow> {
    let id = RunId::new();
    Ok(sqlx::query_as::<_, RunRow>(
        r#"INSERT INTO runs (id, project_id, name, state, max_cycles, config)
           VALUES ($1,$2,$3,'draft',$4,$5) RETURNING *"#,
    )
    .bind(id)
    .bind(new.project_id)
    .bind(&new.name)
    .bind(new.max_cycles as i32)
    .bind(&new.config)
    .fetch_one(store.pool())
    .await?)
}

pub async fn get(store: &Store, id: RunId) -> Result<Option<RunRow>> {
    Ok(sqlx::query_as::<_, RunRow>("SELECT * FROM runs WHERE id=$1")
        .bind(id)
        .fetch_optional(store.pool())
        .await?)
}

pub async fn list_for_project(store: &Store, project_id: ProjectId) -> Result<Vec<RunRow>> {
    Ok(sqlx::query_as::<_, RunRow>(
        "SELECT * FROM runs WHERE project_id=$1 ORDER BY created_at DESC LIMIT 100",
    )
    .bind(project_id)
    .fetch_all(store.pool())
    .await?)
}

pub async fn list_recent(store: &Store, limit: i64) -> Result<Vec<RunRow>> {
    Ok(
        sqlx::query_as::<_, RunRow>("SELECT * FROM runs ORDER BY created_at DESC LIMIT $1")
            .bind(limit)
            .fetch_all(store.pool())
            .await?,
    )
}

pub async fn set_state(store: &Store, id: RunId, state: RunState, cycle: Option<u32>) -> Result<()> {
    let s = state.as_str().to_string();
    let pool = store.pool();
    if let Some(c) = cycle {
        sqlx::query("UPDATE runs SET state=$2, cycle=$3, updated_at=now() WHERE id=$1")
            .bind(id)
            .bind(&s)
            .bind(c as i32)
            .execute(pool)
            .await?;
    } else {
        sqlx::query("UPDATE runs SET state=$2, updated_at=now() WHERE id=$1")
            .bind(id)
            .bind(&s)
            .execute(pool)
            .await?;
    }
    if matches!(state, RunState::Stopped | RunState::Failed | RunState::Gated) {
        sqlx::query("UPDATE runs SET ended_at=now() WHERE id=$1 AND ended_at IS NULL")
            .bind(id)
            .execute(pool)
            .await?;
    }
    Ok(())
}

pub async fn bump_cycle(store: &Store, id: RunId) -> Result<u32> {
    let row: (i32,) = sqlx::query_as(
        "UPDATE runs SET cycle=cycle+1, updated_at=now() WHERE id=$1 RETURNING cycle",
    )
    .bind(id)
    .fetch_one(store.pool())
    .await?;
    Ok(row.0 as u32)
}
