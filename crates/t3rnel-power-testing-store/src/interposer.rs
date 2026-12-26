//! Interposer request log & header-injection rules repository.

use crate::Store;
use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use t3rnel_power_testing_core::*;

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct InterposerRuleRow {
    pub id: i64,
    pub host: String,
    pub path_regex: Option<String>,
    pub headers: Value,
    pub persona: Option<String>,
    pub enabled: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct InterposerRequestRow {
    pub id: i64,
    pub ts: DateTime<Utc>,
    pub run_id: Option<RunId>,
    pub context_id: Option<ContextId>,
    pub persona: Option<String>,
    pub method: String,
    pub url: String,
    pub req_headers: Value,
    pub req_body_sha: Option<String>,
    pub status: Option<i32>,
    pub resp_headers: Value,
    pub resp_body_sha: Option<String>,
    pub duration_ms: Option<i32>,
    pub note: Option<String>,
}

pub async fn list_enabled_rules(store: &Store) -> Result<Vec<InterposerRuleRow>> {
    Ok(sqlx::query_as::<_, InterposerRuleRow>(
        "SELECT * FROM interposer_rules WHERE enabled = TRUE ORDER BY id",
    )
    .fetch_all(store.pool())
    .await?)
}

pub async fn list_all_rules(store: &Store) -> Result<Vec<InterposerRuleRow>> {
    Ok(
        sqlx::query_as::<_, InterposerRuleRow>("SELECT * FROM interposer_rules ORDER BY id DESC")
            .fetch_all(store.pool())
            .await?,
    )
}

pub async fn add_rule(
    store: &Store,
    host: &str,
    path_regex: Option<&str>,
    headers: &BTreeMap<String, String>,
    persona: Option<&str>,
) -> Result<InterposerRuleRow> {
    let hdr_val = serde_json::to_value(headers)?;
    Ok(sqlx::query_as::<_, InterposerRuleRow>(
        r#"INSERT INTO interposer_rules (host, path_regex, headers, persona, enabled)
           VALUES ($1,$2,$3,$4,TRUE)
           RETURNING *"#,
    )
    .bind(host)
    .bind(path_regex)
    .bind(hdr_val)
    .bind(persona)
    .fetch_one(store.pool())
    .await?)
}

pub async fn delete_rule(store: &Store, id: i64) -> Result<()> {
    sqlx::query("DELETE FROM interposer_rules WHERE id=$1")
        .bind(id)
        .execute(store.pool())
        .await?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub async fn record_request(
    store: &Store,
    run_id: Option<RunId>,
    context_id: Option<ContextId>,
    persona: Option<&str>,
    method: &str,
    url: &str,
    req_headers: &Value,
    req_body_sha: Option<&str>,
    status: Option<i32>,
    resp_headers: &Value,
    resp_body_sha: Option<&str>,
    duration_ms: i32,
    note: Option<&str>,
) -> Result<()> {
    sqlx::query(
        r#"INSERT INTO interposer_requests
             (run_id, context_id, persona, method, url, req_headers, req_body_sha,
              status, resp_headers, resp_body_sha, duration_ms, note)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)"#,
    )
    .bind(run_id)
    .bind(context_id)
    .bind(persona)
    .bind(method)
    .bind(url)
    .bind(req_headers)
    .bind(req_body_sha)
    .bind(status)
    .bind(resp_headers)
    .bind(resp_body_sha)
    .bind(duration_ms)
    .bind(note)
    .execute(store.pool())
    .await?;
    Ok(())
}

pub async fn list_requests(store: &Store, limit: i64) -> Result<Vec<InterposerRequestRow>> {
    Ok(sqlx::query_as::<_, InterposerRequestRow>(
        "SELECT * FROM interposer_requests ORDER BY id DESC LIMIT $1",
    )
    .bind(limit)
    .fetch_all(store.pool())
    .await?)
}
