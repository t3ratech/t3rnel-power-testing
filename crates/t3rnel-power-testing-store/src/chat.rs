//! Persistent chat threads and messages repository.

use crate::Store;
use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use t3rnel_power_testing_core::*;

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct ChatThreadRow {
    pub id: ThreadId,
    pub project_id: Option<ProjectId>,
    pub run_id: Option<RunId>,
    pub title: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct ChatMessageRow {
    pub id: MessageId,
    pub thread_id: ThreadId,
    pub role: String,
    pub body: String,
    pub metadata: Value,
    pub created_at: DateTime<Utc>,
}

pub async fn create_thread(
    store: &Store,
    project_id: Option<ProjectId>,
    run_id: Option<RunId>,
    title: &str,
) -> Result<ChatThreadRow> {
    let id = ThreadId::new();
    Ok(sqlx::query_as::<_, ChatThreadRow>(
        r#"INSERT INTO chat_threads (id, project_id, run_id, title)
           VALUES ($1,$2,$3,$4)
           RETURNING *"#,
    )
    .bind(id)
    .bind(project_id)
    .bind(run_id)
    .bind(title)
    .fetch_one(store.pool())
    .await?)
}

pub async fn list_threads(
    store: &Store,
    project_id: Option<ProjectId>,
) -> Result<Vec<ChatThreadRow>> {
    Ok(sqlx::query_as::<_, ChatThreadRow>(
        r#"SELECT * FROM chat_threads
           WHERE ($1::uuid IS NULL OR project_id=$1)
           ORDER BY updated_at DESC LIMIT 50"#,
    )
    .bind(project_id)
    .fetch_all(store.pool())
    .await?)
}

pub async fn append_message(
    store: &Store,
    thread_id: ThreadId,
    role: &str,
    body: &str,
    metadata: &Value,
) -> Result<ChatMessageRow> {
    let id = MessageId::new();
    let mut tx = store.pool().begin().await?;
    sqlx::query("UPDATE chat_threads SET updated_at=now() WHERE id=$1")
        .bind(thread_id)
        .execute(&mut *tx)
        .await?;
    let row = sqlx::query_as::<_, ChatMessageRow>(
        r#"INSERT INTO chat_messages (id, thread_id, role, body, metadata)
           VALUES ($1,$2,$3,$4,$5)
           RETURNING *"#,
    )
    .bind(id)
    .bind(thread_id)
    .bind(role)
    .bind(body)
    .bind(metadata)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(row)
}

pub async fn list_messages(store: &Store, thread_id: ThreadId) -> Result<Vec<ChatMessageRow>> {
    Ok(sqlx::query_as::<_, ChatMessageRow>(
        "SELECT * FROM chat_messages WHERE thread_id=$1 ORDER BY created_at ASC",
    )
    .bind(thread_id)
    .fetch_all(store.pool())
    .await?)
}
