//! Versioned agent prompt proposals: lint/eval gated, operator-approved overrides
//! over the embedded seed prompts in knowledge/prompts/.

use crate::Store;
use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

pub const SUBJECT_CONSTITUTION: &str = "constitution";

#[derive(Debug, Clone, sqlx::FromRow, Serialize, Deserialize)]
pub struct PromptVersionRow {
    pub id: Uuid,
    pub subject: String,
    pub version: i32,
    pub body: String,
    pub status: String,
    pub lint_report: Value,
    pub eval_report: Value,
    pub proposed_by: String,
    pub decided_by: Option<String>,
    pub decided_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct NewPromptVersion {
    pub subject: String,
    pub body: String,
    pub lint_report: Value,
    pub eval_report: Value,
    pub proposed_by: String,
}

pub async fn propose(store: &Store, p: &NewPromptVersion) -> Result<Uuid> {
    let id = Uuid::now_v7();
    let mut tx = store.pool().begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1::text))")
        .bind(&p.subject)
        .execute(&mut *tx)
        .await?;
    let version: i32 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(version),0)+1 FROM prompt_versions WHERE subject=$1",
    )
    .bind(&p.subject)
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query(
        r#"INSERT INTO prompt_versions
           (id, subject, version, body, status, lint_report, eval_report, proposed_by)
           VALUES ($1,$2,$3,$4,'proposed',$5,$6,$7)"#,
    )
    .bind(id)
    .bind(&p.subject)
    .bind(version)
    .bind(&p.body)
    .bind(&p.lint_report)
    .bind(&p.eval_report)
    .bind(&p.proposed_by)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(id)
}

pub async fn list(store: &Store, subject: Option<&str>) -> Result<Vec<PromptVersionRow>> {
    let rows = if let Some(sub) = subject {
        sqlx::query_as::<_, PromptVersionRow>(
            "SELECT * FROM prompt_versions WHERE subject=$1 ORDER BY version DESC",
        )
        .bind(sub)
        .fetch_all(store.pool())
        .await?
    } else {
        sqlx::query_as::<_, PromptVersionRow>(
            "SELECT * FROM prompt_versions ORDER BY subject, version DESC",
        )
        .fetch_all(store.pool())
        .await?
    };
    Ok(rows)
}

pub async fn get(store: &Store, id: Uuid) -> Result<Option<PromptVersionRow>> {
    Ok(
        sqlx::query_as::<_, PromptVersionRow>("SELECT * FROM prompt_versions WHERE id=$1")
            .bind(id)
            .fetch_optional(store.pool())
            .await?,
    )
}

async fn set_status(
    store: &Store,
    id: Uuid,
    status: &str,
    decided_by: Option<&str>,
) -> Result<bool> {
    let res = sqlx::query(
        "UPDATE prompt_versions SET status=$2, decided_by=$3, decided_at=now() WHERE id=$1",
    )
    .bind(id)
    .bind(status)
    .bind(decided_by)
    .execute(store.pool())
    .await?;
    Ok(res.rows_affected() > 0)
}

/// Approves a proposal and supersedes every other approved version of the
/// subject inside a single transaction so exactly one approved body is effective.
pub async fn approve(store: &Store, id: Uuid, decided_by: Option<&str>) -> Result<bool> {
    let mut tx = store.pool().begin().await?;
    let Some(row) = sqlx::query_as::<_, PromptVersionRow>(
        "SELECT * FROM prompt_versions WHERE id=$1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    else {
        return Ok(false);
    };
    if row.status != "proposed" {
        return Ok(false);
    }
    sqlx::query(
        "UPDATE prompt_versions SET status='superseded'
         WHERE subject=$1 AND status='approved' AND id<>$2",
    )
    .bind(&row.subject)
    .bind(id)
    .execute(&mut *tx)
    .await?;

    let res = sqlx::query(
        "UPDATE prompt_versions SET status='approved', decided_by=$2, decided_at=now() WHERE id=$1",
    )
    .bind(id)
    .bind(decided_by)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(res.rows_affected() > 0)
}

pub async fn reject(store: &Store, id: Uuid, decided_by: Option<&str>) -> Result<bool> {
    set_status(store, id, "rejected", decided_by).await
}

/// Latest approved body per subject — the runtime override map.
pub async fn active_bodies(store: &Store) -> Result<Vec<(String, String)>> {
    let rows = list(store, None).await?;
    let mut out: Vec<(String, String)> = Vec::new();
    for r in rows {
        if r.status == "approved" && !out.iter().any(|(s, _)| *s == r.subject) {
            out.push((r.subject, r.body));
        }
    }
    Ok(out)
}
