//! Claims ledger repository.

use crate::Store;
use anyhow::Result;
use chrono::{DateTime, Utc};
use serde_json::Value;
use t3rnel_power_testing_core::*;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ClaimRow {
    pub id: ClaimId,
    pub project_id: ProjectId,
    pub text: String,
    pub source: Value,
    pub module: Option<String>,
    pub surfaces: Value,
    pub verdict: String,
    pub verdict_reason: Option<String>,
    pub covered_by: Value,
    pub stale: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl ClaimRow {
    pub fn to_claim(&self) -> Result<Claim> {
        Ok(Claim {
            id: self.id,
            project_id: self.project_id,
            text: self.text.clone(),
            source: serde_json::from_value(self.source.clone())?,
            module: self.module.clone(),
            surfaces: serde_json::from_value(self.surfaces.clone())?,
            verdict: serde_json::from_value(Value::String(self.verdict.clone()))
                .unwrap_or(ClaimVerdict::NotYetTested),
            verdict_reason: self.verdict_reason.clone(),
            covered_by: serde_json::from_value(self.covered_by.clone())?,
            stale: self.stale,
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

pub async fn upsert(store: &Store, c: &Claim) -> Result<ClaimId> {
    sqlx::query(
        r#"INSERT INTO claims (id, project_id, text, source, module, surfaces, verdict,
                              verdict_reason, covered_by, stale, updated_at)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10, now())
           ON CONFLICT (id) DO UPDATE SET
             text=EXCLUDED.text, source=EXCLUDED.source, module=EXCLUDED.module,
             surfaces=EXCLUDED.surfaces, stale=EXCLUDED.stale, updated_at=now()
           RETURNING id"#,
    )
    .bind(c.id)
    .bind(c.project_id)
    .bind(&c.text)
    .bind(serde_json::to_value(&c.source)?)
    .bind(&c.module)
    .bind(serde_json::to_value(&c.surfaces)?)
    .bind(c.verdict.as_str())
    .bind(&c.verdict_reason)
    .bind(serde_json::to_value(&c.covered_by)?)
    .bind(c.stale)
    .fetch_one(store.pool())
    .await?;
    Ok(c.id)
}

/// Case, spacing and trailing punctuation do not make a different scenario.
pub fn scenario_key(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim_end_matches(['.', ';', '!'])
        .to_lowercase()
}

/// Lists a claim unless the project already lists the same scenario on the same
/// surfaces, so repeated inventory passes only add what is new.
pub async fn insert_if_new(store: &Store, c: &Claim) -> Result<(ClaimId, bool)> {
    let key = scenario_key(&c.text);
    for existing in for_project(store, c.project_id, None).await? {
        if existing.surfaces == c.surfaces && scenario_key(&existing.text) == key {
            return Ok((existing.id, false));
        }
    }
    Ok((upsert(store, c).await?, true))
}

/// Surfaces whose scenarios have been listed: an inventory task finished on them and
/// left at least one scenario observed there.
pub async fn listed_surfaces(store: &Store, project_id: ProjectId) -> Result<Vec<SurfaceId>> {
    let ids: Vec<String> = sqlx::query_scalar(
        r#"SELECT DISTINCT t.payload->>'surface_id'
           FROM a2a_tasks t
           WHERE t.kind='inventory.scenarios' AND t.state='completed'
             AND t.payload->>'project_id'=$1
             AND EXISTS (SELECT 1 FROM claims c
                         WHERE c.project_id=$2 AND c.source->>'type'='observation'
                           AND c.surfaces::jsonb ? (t.payload->>'surface_id'))"#,
    )
    .bind(project_id.to_string())
    .bind(project_id)
    .fetch_all(store.pool())
    .await?;
    Ok(ids.iter().filter_map(|s| SurfaceId::parse(s).ok()).collect())
}

pub async fn set_verdict(
    store: &Store,
    id: ClaimId,
    verdict: ClaimVerdict,
    reason: Option<&str>,
    covered_by: &[String],
) -> Result<()> {
    sqlx::query(
        "UPDATE claims SET verdict=$2, verdict_reason=$3, covered_by=$4, updated_at=now() WHERE id=$1",
    )
    .bind(id)
    .bind(verdict.as_str())
    .bind(reason)
    .bind(serde_json::to_value(covered_by)?)
    .execute(store.pool())
    .await?;
    Ok(())
}

/// The text of another passed scenario of the project whose reason is the same, word for word.
pub async fn verified_with_reason(
    store: &Store,
    project_id: ProjectId,
    id: ClaimId,
    reason: &str,
) -> Result<Option<String>> {
    Ok(sqlx::query_scalar(
        "SELECT text FROM claims WHERE project_id=$1 AND id<>$2 AND verdict='verified'
         AND lower(trim(verdict_reason))=lower(trim($3)) LIMIT 1",
    )
    .bind(project_id)
    .bind(id)
    .bind(reason)
    .fetch_optional(store.pool())
    .await?)
}

pub async fn get(store: &Store, id: ClaimId) -> Result<Option<Claim>> {
    let row = sqlx::query_as::<_, ClaimRow>("SELECT * FROM claims WHERE id=$1")
        .bind(id)
        .fetch_optional(store.pool())
        .await?;
    row.map(|r| r.to_claim()).transpose()
}

/// The project's live claims. A stale one no longer describes the system: only `get` finds it.
pub async fn for_project(
    store: &Store,
    project_id: ProjectId,
    verdict: Option<ClaimVerdict>,
) -> Result<Vec<Claim>> {
    for_project_filtered(store, project_id, verdict, None).await
}

pub async fn for_project_filtered(
    store: &Store,
    project_id: ProjectId,
    verdict: Option<ClaimVerdict>,
    surface_id: Option<SurfaceId>,
) -> Result<Vec<Claim>> {
    let rows = sqlx::query_as::<_, ClaimRow>(
        r#"SELECT * FROM claims
           WHERE project_id=$1 AND NOT stale
             AND ($2::text IS NULL OR verdict=$2)
             AND ($3::text IS NULL OR surfaces::jsonb ? $3)
           ORDER BY created_at"#,
    )
    .bind(project_id)
    .bind(verdict.map(|v| v.as_str().to_string()))
    .bind(surface_id.map(|s| s.to_string()))
    .fetch_all(store.pool())
    .await?;
    rows.iter().map(|r| r.to_claim()).collect()
}

pub async fn rollup(store: &Store, project_id: ProjectId) -> Result<Value> {
    let rows = for_project(store, project_id, None).await?;
    let stale: i64 = sqlx::query_scalar("SELECT count(*) FROM claims WHERE project_id=$1 AND stale")
        .bind(project_id)
        .fetch_one(store.pool())
        .await?;
    let mut counts = serde_json::Map::new();
    for c in &rows {
        let k = c.verdict.as_str().to_string();
        let next = counts.get(&k).and_then(|v| v.as_u64()).unwrap_or(0) + 1;
        counts.insert(k, serde_json::json!(next));
    }
    Ok(serde_json::json!({
        "total": rows.len(),
        "by_verdict": counts,
        "stale": stale,
    }))
}
