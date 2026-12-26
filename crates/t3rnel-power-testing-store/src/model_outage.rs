//! Whether the workers' language models answer. Workers write it; the project page and `t3pt` show it.

use crate::Store;
use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::Serialize;

/// Kept beside the settings, but it is not one: only allowlisted keys are listed or merged.
const KEY: &str = "models.outage";

#[derive(Debug, Clone, PartialEq, Serialize, sqlx::FromRow)]
pub struct ModelOutage {
    /// When a worker first found that no model answers.
    pub since: DateTime<Utc>,
    /// When a worker last tried.
    pub last_try: DateTime<Utc>,
    /// What each model did.
    pub why: String,
}

/// A worker tries again at least every five minutes, plus the time its models take to refuse. A
/// record nobody has renewed for this long was left behind by a worker that is gone or stuck.
const RENEWED_WITHIN: chrono::Duration = chrono::Duration::minutes(15);

impl ModelOutage {
    /// Whether workers are still waiting for a model at `now`.
    pub fn is_on(&self, now: DateTime<Utc>) -> bool {
        now - self.last_try < RENEWED_WITHIN
    }
}

/// Notes that no model answers. An outage that is already known keeps its beginning.
pub async fn record(store: &Store, why: &str) -> Result<()> {
    sqlx::query(
        "INSERT INTO settings (key, value, updated_at)
         VALUES ($1, jsonb_build_object('since', now(), 'why', $2::text)::text, now())
         ON CONFLICT (key) DO UPDATE
         SET value = (settings.value::jsonb || jsonb_build_object('why', $2::text))::text, updated_at = now()",
    )
    .bind(KEY)
    .bind(why)
    .execute(store.pool())
    .await?;
    Ok(())
}

pub async fn clear(store: &Store) -> Result<()> {
    sqlx::query("DELETE FROM settings WHERE key=$1").bind(KEY).execute(store.pool()).await?;
    Ok(())
}

pub async fn current(store: &Store) -> Result<Option<ModelOutage>> {
    Ok(sqlx::query_as(
        "SELECT (value::jsonb->>'since')::timestamptz AS since, updated_at AS last_try,
                value::jsonb->>'why' AS why
         FROM settings WHERE key=$1",
    )
    .bind(KEY)
    .fetch_optional(store.pool())
    .await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_that_is_not_renewed_is_not_an_outage() {
        let now = Utc::now();
        let tried = |minutes| ModelOutage {
            since: now - chrono::Duration::hours(5),
            last_try: now - chrono::Duration::minutes(minutes),
            why: "a is rate limited".into(),
        };
        assert!(tried(0).is_on(now) && tried(10).is_on(now));
        assert!(!tried(16).is_on(now));
    }
}
