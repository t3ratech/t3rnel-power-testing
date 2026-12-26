//! Agent registry repository.

use crate::Store;
use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use t3rnel_power_testing_core::*;

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct AgentRow {
    pub agent_id: AgentId,
    pub name: String,
    pub role: String,
    pub card: Value,
    pub endpoint: Option<String>,
    pub status: String,
    pub registered_at: DateTime<Utc>,
}

pub async fn register(
    store: &Store,
    agent_id: AgentId,
    name: &str,
    role: &str,
    card: &Value,
    endpoint: Option<&str>,
    status: &str,
) -> Result<()> {
    sqlx::query(
        r#"INSERT INTO agent_registry (agent_id, name, role, card, endpoint, status)
           VALUES ($1,$2,$3,$4,$5,$6)
           ON CONFLICT (agent_id) DO UPDATE SET
             name=EXCLUDED.name, role=EXCLUDED.role, card=EXCLUDED.card,
             endpoint=EXCLUDED.endpoint, status=EXCLUDED.status"#,
    )
    .bind(agent_id)
    .bind(name)
    .bind(role)
    .bind(card)
    .bind(endpoint)
    .bind(status)
    .execute(store.pool())
    .await?;
    Ok(())
}

pub async fn list(store: &Store) -> Result<Vec<AgentRow>> {
    Ok(sqlx::query_as::<_, AgentRow>(
        "SELECT * FROM agent_registry ORDER BY registered_at DESC",
    )
    .fetch_all(store.pool())
    .await?)
}

pub async fn for_role(store: &Store, role: AgentRole) -> Result<Option<AgentRow>> {
    Ok(sqlx::query_as::<_, AgentRow>(
        "SELECT * FROM agent_registry WHERE role=$1 ORDER BY registered_at DESC LIMIT 1",
    )
    .bind(role.as_str())
    .fetch_optional(store.pool())
    .await?)
}

pub async fn set_status(store: &Store, agent_id: AgentId, status: &str) -> Result<()> {
    sqlx::query("UPDATE agent_registry SET status=$2 WHERE agent_id=$1")
        .bind(agent_id)
        .bind(status)
        .execute(store.pool())
        .await?;
    Ok(())
}
