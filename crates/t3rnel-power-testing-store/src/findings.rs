//! Findings repository.

use crate::{escape_like_pattern, Store};
use anyhow::Result;
use chrono::{DateTime, Utc};
use serde_json::Value;
use t3rnel_power_testing_core::*;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct FindingRow {
    pub id: FindingId,
    pub project_id: ProjectId,
    pub run_id: RunId,
    pub cycle: Option<i32>,
    pub title: String,
    pub description: String,
    pub severity: String,
    pub status: String,
    pub source: String,
    pub surface: Option<SurfaceId>,
    pub state_fingerprint: Option<String>,
    pub repro: Value,
    pub evidence: Value,
    pub judge: Option<Value>,
    pub flake: Option<Value>,
    pub module: Option<String>,
    pub claim_ids: Value,
    pub owner_hint: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl FindingRow {
    pub fn to_finding(&self) -> Result<Finding> {
        Ok(Finding {
            id: self.id,
            project_id: self.project_id,
            run_id: self.run_id,
            cycle: self.cycle.map(|c| c as u32),
            title: self.title.clone(),
            description: self.description.clone(),
            severity: Severity::parse(&self.severity).unwrap_or(Severity::Medium),
            status: FindingStatus::parse(&self.status).unwrap_or(FindingStatus::Candidate),
            source: self.source.clone(),
            surface: self.surface,
            state_fingerprint: self.state_fingerprint.clone(),
            repro: serde_json::from_value(self.repro.clone())?,
            evidence: serde_json::from_value(self.evidence.clone())?,
            judge: self
                .judge
                .clone()
                .and_then(|v| serde_json::from_value(v).ok()),
            flake: self
                .flake
                .clone()
                .and_then(|v| serde_json::from_value(v).ok()),
            module: self.module.clone(),
            claim_ids: serde_json::from_value(self.claim_ids.clone())?,
            owner_hint: self.owner_hint.clone(),
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

/// Records another sighting of an existing finding: new repro steps and the claims it breaks are
/// merged in, and its status, Judge verdict, evidence and severity are kept. (Upserting the
/// duplicate used to reset a judged finding, even a rejected one, to a fresh candidate.)
/// Only a fixed finding changes: seen after its fix it is open again, for the Judge to replay
/// afresh. Returns whether that happened.
pub async fn record_occurrence(store: &Store, id: FindingId, repro: &[String], claim_ids: &[ClaimId]) -> Result<bool> {
    let mut tx = store.pool().begin().await?;
    let was: Option<(String,)> = sqlx::query_as("SELECT status FROM findings WHERE id=$1 FOR UPDATE")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
    let reopened = was.is_some_and(|(status,)| status == FindingStatus::Fixed.as_str());
    if reopened {
        sqlx::query("INSERT INTO finding_events (finding_id, note) VALUES ($1, 'Seen again after it was marked fixed.')")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("UPDATE findings SET status='candidate', judge=NULL, flake=NULL WHERE id=$1")
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query(
        r#"UPDATE findings
           SET repro = (SELECT coalesce(jsonb_agg(DISTINCT x), '[]'::jsonb)
                        FROM jsonb_array_elements(
                          (CASE WHEN jsonb_typeof(repro)='array' THEN repro ELSE '[]'::jsonb END)
                          || $2) x),
               claim_ids = (SELECT coalesce(jsonb_agg(DISTINCT x), '[]'::jsonb)
                            FROM jsonb_array_elements(claim_ids || $3) x),
               updated_at = now()
           WHERE id = $1"#,
    )
    .bind(id)
    .bind(serde_json::to_value(repro)?)
    .bind(serde_json::to_value(claim_ids)?)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(reopened)
}

pub async fn upsert(store: &Store, f: &Finding) -> Result<FindingId> {
    let judge_val: Option<Value> = f.judge.as_ref().map(serde_json::to_value).transpose()?;
    let flake_val: Option<Value> = f.flake.as_ref().map(serde_json::to_value).transpose()?;
    sqlx::query(
        r#"INSERT INTO findings (id, project_id, run_id, cycle, title, description, severity,
             status, source, surface, state_fingerprint, repro, evidence, judge, flake,
             module, claim_ids, owner_hint)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18)
           ON CONFLICT (id) DO UPDATE SET
             status=EXCLUDED.status, severity=EXCLUDED.severity,
             evidence=EXCLUDED.evidence, judge=EXCLUDED.judge, flake=EXCLUDED.flake,
             updated_at=now()"#,
    )
    .bind(f.id)
    .bind(f.project_id)
    .bind(f.run_id)
    .bind(f.cycle.map(|c| c as i32))
    .bind(&f.title)
    .bind(&f.description)
    .bind(f.severity.as_str())
    .bind(f.status.as_str())
    .bind(&f.source)
    .bind(f.surface)
    .bind(&f.state_fingerprint)
    .bind(serde_json::to_value(&f.repro)?)
    .bind(serde_json::to_value(&f.evidence)?)
    .bind(judge_val)
    .bind(flake_val)
    .bind(&f.module)
    .bind(serde_json::to_value(&f.claim_ids)?)
    .bind(&f.owner_hint)
    .execute(store.pool())
    .await?;
    Ok(f.id)
}

pub async fn get(store: &Store, id: FindingId) -> Result<Option<Finding>> {
    let row = sqlx::query_as::<_, FindingRow>("SELECT * FROM findings WHERE id=$1")
        .bind(id)
        .fetch_optional(store.pool())
        .await?;
    row.map(|r| r.to_finding()).transpose()
}

pub async fn for_run(store: &Store, run_id: RunId) -> Result<Vec<Finding>> {
    let rows = sqlx::query_as::<_, FindingRow>(
        "SELECT * FROM findings WHERE run_id=$1 ORDER BY created_at",
    )
    .bind(run_id)
    .fetch_all(store.pool())
    .await?;
    let mut out: Vec<Finding> = rows
        .iter()
        .map(|r| r.to_finding())
        .collect::<Result<Vec<_>>>()?;
    out.sort_by(|a, b| b.severity.cmp(&a.severity).then(a.created_at.cmp(&b.created_at)));
    Ok(out)
}

pub async fn for_project(
    store: &Store,
    project_id: ProjectId,
    status: Option<FindingStatus>,
) -> Result<Vec<Finding>> {
    for_project_filtered(store, project_id, status, None, None, None).await
}

pub async fn for_project_filtered(
    store: &Store,
    project_id: ProjectId,
    status: Option<FindingStatus>,
    surface_id: Option<SurfaceId>,
    run_id: Option<RunId>,
    severity: Option<Severity>,
) -> Result<Vec<Finding>> {
    let rows = sqlx::query_as::<_, FindingRow>(
        r#"SELECT * FROM findings
           WHERE project_id=$1
             AND ($2::text IS NULL OR status=$2)
             AND ($3::uuid IS NULL OR surface=$3)
             AND ($4::uuid IS NULL OR run_id=$4)
             AND ($5::text IS NULL OR severity=$5)
           ORDER BY created_at DESC LIMIT 500"#,
    )
    .bind(project_id)
    .bind(status.map(|s| s.as_str().to_string()))
    .bind(surface_id.map(|s| s.as_uuid()))
    .bind(run_id.map(|r| r.as_uuid()))
    .bind(severity.map(|s| s.as_str().to_string()))
    .fetch_all(store.pool())
    .await?;
    let mut out: Vec<Finding> = rows
        .iter()
        .map(|r| r.to_finding())
        .collect::<Result<Vec<_>>>()?;
    out.sort_by(|a, b| b.severity.cmp(&a.severity).then(b.created_at.cmp(&a.created_at)));
    Ok(out)
}

/// The finding a new one repeats: an open one before a fixed one, never a rejected one.
pub async fn find_duplicate(
    store: &Store,
    project_id: ProjectId,
    state_fingerprint: Option<&str>,
    title: &str,
) -> Result<Option<FindingId>> {
    let norm = normalize_claim_text(title);
    let prefix: String = norm.chars().take(60).collect();
    let escaped = escape_like_pattern(&prefix);
    let row: Option<(FindingId,)> = sqlx::query_as(
        r#"SELECT id FROM findings
           WHERE project_id=$1 AND status NOT IN ('rejected','duplicate')
             AND lower(regexp_replace(title, '\s+', ' ', 'g')) LIKE '%' || $2 || '%' ESCAPE '\'
             AND ($3::text IS NULL OR state_fingerprint=$3)
           ORDER BY status = 'fixed', created_at DESC LIMIT 1"#,
    )
    .bind(project_id)
    .bind(&escaped)
    .bind(state_fingerprint)
    .fetch_optional(store.pool())
    .await?;
    Ok(row.map(|r| r.0))
}

/// The open finding a deterministic check already raised on a surface, if any. A check that
/// fails on many pages is one defect with many locations, not one finding per page.
pub async fn open_for_check(
    store: &Store,
    project_id: ProjectId,
    surface: SurfaceId,
    check_source: &str,
) -> Result<Option<Finding>> {
    let row = sqlx::query_as::<_, FindingRow>(
        r#"SELECT * FROM findings
           WHERE project_id=$1 AND surface=$2 AND source=$3
             AND status NOT IN ('rejected','duplicate','fixed')
           ORDER BY created_at ASC LIMIT 1"#,
    )
    .bind(project_id)
    .bind(surface.as_uuid())
    .bind(check_source)
    .fetch_optional(store.pool())
    .await?;
    row.map(|r| r.to_finding()).transpose()
}

pub async fn set_status(store: &Store, id: FindingId, status: FindingStatus) -> Result<()> {
    sqlx::query("UPDATE findings SET status=$2, updated_at=now() WHERE id=$1")
        .bind(id)
        .bind(status.as_str())
        .execute(store.pool())
        .await?;
    Ok(())
}

/// One step in a finding's life: a new status, a note, or both.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct FindingEvent {
    pub id: i64,
    pub status: Option<String>,
    pub note: String,
    pub at: DateTime<Utc>,
}

/// Adds a note to a finding's history. Status changes are recorded by the database itself.
pub async fn add_note(store: &Store, id: FindingId, note: &str) -> Result<()> {
    sqlx::query("INSERT INTO finding_events (finding_id, note) VALUES ($1, $2)")
        .bind(id)
        .bind(note)
        .execute(store.pool())
        .await?;
    Ok(())
}

/// The steps recorded after event `after`, oldest first.
pub async fn events_after(store: &Store, id: FindingId, after: i64) -> Result<Vec<FindingEvent>> {
    Ok(sqlx::query_as("SELECT id, status, note, at FROM finding_events WHERE finding_id=$1 AND id>$2 ORDER BY id")
        .bind(id)
        .bind(after)
        .fetch_all(store.pool())
        .await?)
}

/// Findings whose marker (`<marker_prefix><finding id>`, JSON with the last sent `event`) is missing
/// or behind their history. The newest come first, so a new bug never waits behind a backlog.
pub async fn behind(store: &Store, marker_prefix: &str, limit: i64) -> Result<Vec<Finding>> {
    let rows = sqlx::query_as::<_, FindingRow>(
        r#"SELECT f.* FROM findings f
           LEFT JOIN settings s ON s.key = $1 || f.id::text
           WHERE s.key IS NULL
              OR COALESCE((s.value::jsonb->>'event')::bigint, -1)
                 < COALESCE((SELECT max(e.id) FROM finding_events e WHERE e.finding_id = f.id), 0)
           ORDER BY f.created_at DESC LIMIT $2"#,
    )
    .bind(marker_prefix)
    .bind(limit)
    .fetch_all(store.pool())
    .await?;
    rows.iter().map(|r| r.to_finding()).collect()
}
