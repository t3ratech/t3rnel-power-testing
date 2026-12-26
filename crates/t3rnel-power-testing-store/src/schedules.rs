//! Scheduled runs repository with atomic due-schedule claiming and 5-field cron evaluation.

use crate::Store;
use anyhow::{bail, Result};
use chrono::{DateTime, Datelike, Duration, Timelike, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use t3rnel_power_testing_core::{ProjectId, RunId};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct ScheduleRow {
    pub id: Uuid,
    pub project_id: ProjectId,
    pub name: String,
    pub cron_expr: Option<String>,
    pub interval_secs: Option<i64>,
    pub max_cycles: i32,
    pub config: Value,
    pub enabled: bool,
    pub next_run_at: DateTime<Utc>,
    pub last_run_at: Option<DateTime<Utc>>,
    pub last_run_id: Option<RunId>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewSchedule {
    pub project_id: ProjectId,
    pub name: String,
    pub cron_expr: Option<String>,
    pub interval_secs: Option<i64>,
    pub max_cycles: u32,
    pub config: Value,
    pub enabled: bool,
}

pub async fn create(store: &Store, new: &NewSchedule) -> Result<ScheduleRow> {
    if new.cron_expr.as_deref().map(str::trim).filter(|s| !s.is_empty()).is_none()
        && new.interval_secs.unwrap_or(0) <= 0
    {
        bail!("schedule requires either a valid cron_expr or positive interval_secs");
    }
    let next_run_at = compute_next_fire(
        new.cron_expr.as_deref(),
        new.interval_secs,
        Utc::now(),
    )?;
    let id = Uuid::now_v7();
    Ok(sqlx::query_as::<_, ScheduleRow>(
        r#"INSERT INTO schedules
             (id, project_id, name, cron_expr, interval_secs, max_cycles, config, enabled, next_run_at)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)
           RETURNING *"#,
    )
    .bind(id)
    .bind(new.project_id)
    .bind(&new.name)
    .bind(new.cron_expr.as_deref().map(str::trim).filter(|s| !s.is_empty()))
    .bind(new.interval_secs)
    .bind(new.max_cycles as i32)
    .bind(&new.config)
    .bind(new.enabled)
    .bind(next_run_at)
    .fetch_one(store.pool())
    .await?)
}

pub async fn get(store: &Store, id: Uuid) -> Result<Option<ScheduleRow>> {
    Ok(sqlx::query_as::<_, ScheduleRow>("SELECT * FROM schedules WHERE id=$1")
        .bind(id)
        .fetch_optional(store.pool())
        .await?)
}

pub async fn list_for_project(store: &Store, project_id: ProjectId) -> Result<Vec<ScheduleRow>> {
    Ok(sqlx::query_as::<_, ScheduleRow>(
        "SELECT * FROM schedules WHERE project_id=$1 ORDER BY created_at DESC",
    )
    .bind(project_id)
    .fetch_all(store.pool())
    .await?)
}

pub async fn list_all(store: &Store) -> Result<Vec<ScheduleRow>> {
    Ok(
        sqlx::query_as::<_, ScheduleRow>("SELECT * FROM schedules ORDER BY next_run_at ASC")
            .fetch_all(store.pool())
            .await?,
    )
}

pub async fn set_enabled(store: &Store, id: Uuid, enabled: bool) -> Result<Option<ScheduleRow>> {
    Ok(sqlx::query_as::<_, ScheduleRow>(
        "UPDATE schedules SET enabled=$2, updated_at=now() WHERE id=$1 RETURNING *",
    )
    .bind(id)
    .bind(enabled)
    .fetch_optional(store.pool())
    .await?)
}

pub async fn delete(store: &Store, id: Uuid) -> Result<bool> {
    let res = sqlx::query("DELETE FROM schedules WHERE id=$1")
        .bind(id)
        .execute(store.pool())
        .await?;
    Ok(res.rows_affected() > 0)
}

/// Atomically claims due enabled schedules, advancing `next_run_at` to avoid double-firing across instances.
pub async fn claim_due(store: &Store, limit: i64) -> Result<Vec<ScheduleRow>> {
    let mut tx = store.pool().begin().await?;
    let due = sqlx::query_as::<_, ScheduleRow>(
        r#"SELECT * FROM schedules
           WHERE enabled = TRUE AND next_run_at <= now()
           ORDER BY next_run_at ASC
           LIMIT $1
           FOR UPDATE SKIP LOCKED"#,
    )
    .bind(limit.max(1))
    .fetch_all(&mut *tx)
    .await?;

    let now = Utc::now();
    for sched in &due {
        let next = compute_next_fire(sched.cron_expr.as_deref(), sched.interval_secs, now)
            .unwrap_or_else(|_| now + Duration::hours(1));
        sqlx::query(
            "UPDATE schedules SET last_run_at=$2, next_run_at=$3, updated_at=now() WHERE id=$1",
        )
        .bind(sched.id)
        .bind(now)
        .bind(next)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(due)
}

pub async fn record_fired(store: &Store, id: Uuid, run_id: RunId) -> Result<()> {
    sqlx::query("UPDATE schedules SET last_run_id=$2, updated_at=now() WHERE id=$1")
        .bind(id)
        .bind(run_id)
        .execute(store.pool())
        .await?;
    Ok(())
}

/// Computes the next UTC fire time from either a 5-field cron expression or an interval in seconds.
pub fn compute_next_fire(
    cron_expr: Option<&str>,
    interval_secs: Option<i64>,
    from: DateTime<Utc>,
) -> Result<DateTime<Utc>> {
    if let Some(expr) = cron_expr.map(str::trim).filter(|s| !s.is_empty()) {
        return next_cron_utc(expr, from);
    }
    let secs = interval_secs.unwrap_or(0);
    if secs <= 0 {
        bail!("schedule interval_secs must be positive");
    }
    Ok(from + Duration::seconds(secs.max(10)))
}

fn next_cron_utc(expr: &str, from: DateTime<Utc>) -> Result<DateTime<Utc>> {
    let fields: Vec<&str> = expr.split_whitespace().collect();
    if fields.len() != 5 {
        bail!("cron expression must have exactly 5 fields (min hour dom month dow)");
    }
    let mins = parse_cron_field(fields[0], 0, 59)?;
    let hours = parse_cron_field(fields[1], 0, 23)?;
    let doms = parse_cron_field(fields[2], 1, 31)?;
    let months = parse_cron_field(fields[3], 1, 12)?;
    let dows = parse_cron_field(fields[4], 0, 6)?;

    // Start from the next whole minute and scan up to 366 days.
    let mut candidate = from
        .with_second(0)
        .and_then(|d| d.with_nanosecond(0))
        .unwrap_or(from)
        + Duration::minutes(1);
    for _ in 0..(366 * 24 * 60) {
        let m = candidate.minute();
        let h = candidate.hour();
        let dom = candidate.day();
        let mo = candidate.month();
        let dow = candidate.weekday().num_days_from_sunday();
        if mins.contains(&m)
            && hours.contains(&h)
            && doms.contains(&dom)
            && months.contains(&mo)
            && dows.contains(&dow)
        {
            return Ok(candidate);
        }
        candidate += Duration::minutes(1);
    }
    bail!("cron expression '{}' has no matching fire time within 366 days", expr)
}

fn parse_cron_field(spec: &str, min: u32, max: u32) -> Result<Vec<u32>> {
    let mut out = Vec::new();
    for part in spec.split(',') {
        let (range_part, step) = if let Some((r, s)) = part.split_once('/') {
            let st: u32 = s.parse().map_err(|_| anyhow::anyhow!("invalid cron step '{}'", s))?;
            if st == 0 {
                bail!("cron step cannot be zero");
            }
            (r, st)
        } else {
            (part, 1)
        };
        let (start, end) = if range_part == "*" {
            (min, max)
        } else if let Some((a, b)) = range_part.split_once('-') {
            let sa: u32 = a.parse().map_err(|_| anyhow::anyhow!("invalid cron value '{}'", a))?;
            let sb: u32 = b.parse().map_err(|_| anyhow::anyhow!("invalid cron value '{}'", b))?;
            (sa, sb)
        } else {
            let v: u32 = range_part
                .parse()
                .map_err(|_| anyhow::anyhow!("invalid cron value '{}'", range_part))?;
            (v, v)
        };
        if start < min || end > max || start > end {
            bail!("cron value '{}' out of bounds [{}, {}]", part, min, max);
        }
        let mut cur = start;
        while cur <= end {
            if !out.contains(&cur) {
                out.push(cur);
            }
            cur += step;
        }
    }
    if out.is_empty() {
        bail!("empty cron field '{}'", spec);
    }
    Ok(out)
}
