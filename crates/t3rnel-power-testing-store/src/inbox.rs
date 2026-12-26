//! Operator inbox repository.

use crate::Store;
use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use t3rnel_power_testing_core::*;

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct InboxRow {
    pub id: InboxId,
    pub project_id: ProjectId,
    pub run_id: Option<RunId>,
    pub kind: String,
    pub question: String,
    pub options: Value,
    pub blocking: bool,
    pub context_refs: Value,
    pub answer: Option<String>,
    pub status: String,
    pub created_at: DateTime<Utc>,
    pub answered_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone)]
pub struct NewInboxItem {
    pub project_id: ProjectId,
    pub run_id: Option<RunId>,
    pub kind: String,
    pub question: String,
    pub options: Vec<String>,
    pub blocking: bool,
    pub context_refs: Vec<String>,
}

pub async fn insert(store: &Store, item: &NewInboxItem) -> Result<InboxRow> {
    let id = InboxId::new();
    let opts = serde_json::to_value(&item.options)?;
    let refs = serde_json::to_value(&item.context_refs)?;
    Ok(sqlx::query_as::<_, InboxRow>(
        r#"INSERT INTO operator_inbox
             (id, project_id, run_id, kind, question, options, blocking, context_refs, status)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,'open')
           RETURNING *"#,
    )
    .bind(id)
    .bind(item.project_id)
    .bind(item.run_id)
    .bind(&item.kind)
    .bind(&item.question)
    .bind(opts)
    .bind(item.blocking)
    .bind(refs)
    .fetch_one(store.pool())
    .await?)
}

pub async fn list(
    store: &Store,
    project_id: Option<ProjectId>,
    status: Option<&str>,
) -> Result<Vec<InboxRow>> {
    Ok(sqlx::query_as::<_, InboxRow>(
        r#"SELECT * FROM operator_inbox
           WHERE ($1::uuid IS NULL OR project_id=$1)
             AND ($2::text IS NULL OR status=$2)
           ORDER BY created_at DESC LIMIT 200"#,
    )
    .bind(project_id)
    .bind(status)
    .fetch_all(store.pool())
    .await?)
}

pub async fn get(store: &Store, id: InboxId) -> Result<Option<InboxRow>> {
    Ok(
        sqlx::query_as::<_, InboxRow>("SELECT * FROM operator_inbox WHERE id=$1")
            .bind(id)
            .fetch_optional(store.pool())
            .await?,
    )
}

pub async fn answer(store: &Store, id: InboxId, answer: &str) -> Result<Option<InboxRow>> {
    Ok(sqlx::query_as::<_, InboxRow>(
        r#"UPDATE operator_inbox
           SET answer=$2, status='answered', answered_at=now()
           WHERE id=$1
           RETURNING *"#,
    )
    .bind(id)
    .bind(answer)
    .fetch_optional(store.pool())
    .await?)
}
