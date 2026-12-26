//! Observations and surface-model state transitions repository.

use crate::Store;
use anyhow::Result;
use chrono::{DateTime, Utc};
use serde_json::Value;
use t3rnel_power_testing_core::*;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ObservationRow {
    pub id: ObservationId,
    pub run_id: RunId,
    pub surface_id: SurfaceId,
    pub url: String,
    pub state_fingerprint: String,
    pub persona: Option<String>,
    pub theme: Option<String>,
    pub locale: Option<String>,
    pub viewport: Option<String>,
    pub build: Value,
    pub artefacts: Value,
    pub summary: Value,
    pub captured_at: DateTime<Utc>,
}

impl ObservationRow {
    pub fn to_observation(&self) -> Result<Observation> {
        Ok(Observation {
            id: self.id,
            run_id: self.run_id,
            surface_id: self.surface_id,
            url: self.url.clone(),
            state_fingerprint: self.state_fingerprint.clone(),
            persona: self.persona.clone(),
            theme: self.theme.clone(),
            locale: self.locale.clone(),
            viewport: self.viewport.clone(),
            build: serde_json::from_value(self.build.clone())?,
            artefacts: serde_json::from_value(self.artefacts.clone())?,
            summary: serde_json::from_value(self.summary.clone())?,
            captured_at: self.captured_at,
        })
    }
}

pub async fn insert(store: &Store, o: &Observation) -> Result<ObservationId> {
    sqlx::query(
        r#"INSERT INTO observations (id, run_id, surface_id, url, state_fingerprint, persona,
             theme, locale, viewport, build, artefacts, summary, captured_at)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13)"#,
    )
    .bind(o.id)
    .bind(o.run_id)
    .bind(o.surface_id)
    .bind(&o.url)
    .bind(&o.state_fingerprint)
    .bind(&o.persona)
    .bind(&o.theme)
    .bind(&o.locale)
    .bind(&o.viewport)
    .bind(serde_json::to_value(&o.build)?)
    .bind(serde_json::to_value(&o.artefacts)?)
    .bind(serde_json::to_value(&o.summary)?)
    .bind(o.captured_at)
    .execute(store.pool())
    .await?;
    Ok(o.id)
}

pub async fn get(store: &Store, id: ObservationId) -> Result<Option<Observation>> {
    let row = sqlx::query_as::<_, ObservationRow>("SELECT * FROM observations WHERE id=$1")
        .bind(id)
        .fetch_optional(store.pool())
        .await?;
    row.map(|r| r.to_observation()).transpose()
}

pub async fn for_run(store: &Store, run_id: RunId, limit: i64) -> Result<Vec<Observation>> {
    let rows = sqlx::query_as::<_, ObservationRow>(
        "SELECT * FROM observations WHERE run_id=$1 ORDER BY captured_at DESC LIMIT $2",
    )
    .bind(run_id)
    .bind(limit)
    .fetch_all(store.pool())
    .await?;
    rows.iter().map(|r| r.to_observation()).collect()
}

pub async fn by_fingerprint(store: &Store, run_id: RunId, fp: &str) -> Result<Vec<Observation>> {
    let rows = sqlx::query_as::<_, ObservationRow>(
        "SELECT * FROM observations WHERE run_id=$1 AND state_fingerprint=$2 ORDER BY captured_at",
    )
    .bind(run_id)
    .bind(fp)
    .fetch_all(store.pool())
    .await?;
    rows.iter().map(|r| r.to_observation()).collect()
}

#[allow(clippy::too_many_arguments)]
pub async fn touch_state(
    store: &Store,
    surface_id: SurfaceId,
    fingerprint: &str,
    url_pattern: Option<&str>,
    title: Option<&str>,
    headings: &[String],
    run_id: RunId,
) -> Result<StateId> {
    let id = StateId::new();
    let row: (StateId,) = sqlx::query_as(
        r#"INSERT INTO surface_states (id, surface_id, fingerprint, url_pattern, title,
             headings, first_seen_run, last_seen_run, visit_count, is_new)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$7,1,true)
           ON CONFLICT (surface_id, fingerprint) DO UPDATE SET
             last_seen_run=EXCLUDED.last_seen_run,
             visit_count=surface_states.visit_count+1,
             is_new=(surface_states.first_seen_run = EXCLUDED.last_seen_run),
             title=COALESCE(EXCLUDED.title, surface_states.title)
           RETURNING id"#,
    )
    .bind(id)
    .bind(surface_id)
    .bind(fingerprint)
    .bind(url_pattern)
    .bind(title)
    .bind(serde_json::to_value(headings)?)
    .bind(run_id)
    .fetch_one(store.pool())
    .await?;
    Ok(row.0)
}

pub async fn record_transition(
    store: &Store,
    surface_id: SurfaceId,
    from_fp: &str,
    to_fp: &str,
    via: &str,
) -> Result<()> {
    sqlx::query(
        r#"INSERT INTO state_transitions (surface_id, from_fingerprint, to_fingerprint, via, count)
           VALUES ($1,$2,$3,$4,1)
           ON CONFLICT (surface_id, from_fingerprint, to_fingerprint, via)
           DO UPDATE SET count=state_transitions.count+1"#,
    )
    .bind(surface_id)
    .bind(from_fp)
    .bind(to_fp)
    .bind(via)
    .execute(store.pool())
    .await?;
    Ok(())
}

pub async fn for_run_surface(
    store: &Store,
    run_id: Option<RunId>,
    surface_id: Option<SurfaceId>,
    limit: i64,
) -> Result<Vec<Observation>> {
    let rows = sqlx::query_as::<_, ObservationRow>(
        r#"SELECT * FROM observations
           WHERE ($1::uuid IS NULL OR run_id = $1)
             AND ($2::uuid IS NULL OR surface_id = $2)
           ORDER BY captured_at DESC
           LIMIT $3"#,
    )
    .bind(run_id.map(|r| r.as_uuid()))
    .bind(surface_id.map(|s| s.as_uuid()))
    .bind(limit.max(1))
    .fetch_all(store.pool())
    .await?;
    rows.iter().map(|r| r.to_observation()).collect()
}

pub async fn new_states(store: &Store, run_id: RunId) -> Result<Vec<Value>> {
    let rows = sqlx::query_as::<_, (Value,)>(
        r#"SELECT row_to_json(s.*) FROM surface_states s
           WHERE s.first_seen_run=$1 ORDER BY s.last_seen_run DESC"#,
    )
    .bind(run_id)
    .fetch_all(store.pool())
    .await?;
    Ok(rows.into_iter().map(|r| r.0).collect())
}

pub async fn count_discovered_in_run(store: &Store, run_id: RunId) -> Result<usize> {
    let (n,): (i64,) = sqlx::query_as(
        "SELECT count(*) FROM surface_states WHERE first_seen_run=$1",
    )
    .bind(run_id)
    .fetch_one(store.pool())
    .await?;
    Ok(n.max(0) as usize)
}

/// Returns surface states seen in `run_id` that do not yet have any `check_result`
/// event persisted for `(run_id, surface_id, fingerprint)`.
pub async fn uninspected_states(store: &Store, run_id: RunId) -> Result<Vec<Value>> {
    let rows = sqlx::query_as::<_, (Value,)>(
        r#"SELECT row_to_json(s.*)
           FROM surface_states s
           WHERE (s.first_seen_run=$1 OR s.last_seen_run=$1)
             AND NOT EXISTS (
               SELECT 1 FROM events e
               WHERE e.run_id = $1
                 AND e.kind = 'check_result'
                 AND e.payload->>'surface_id' = s.surface_id::text
                 AND e.payload->>'state_fingerprint' = s.fingerprint
             )
           ORDER BY s.last_seen_run DESC"#,
    )
    .bind(run_id)
    .fetch_all(store.pool())
    .await?;
    Ok(rows.into_iter().map(|r| r.0).collect())
}
