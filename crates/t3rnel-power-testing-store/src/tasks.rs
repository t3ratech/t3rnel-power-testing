//! A2A tasks repository with idempotency keys, tool-call history appends, and worker queue claiming.

use crate::Store;
use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use t3rnel_power_testing_core::*;

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct TaskRow {
    pub id: TaskId,
    pub context_id: ContextId,
    pub agent_id: AgentId,
    pub run_id: RunId,
    pub cycle: i32,
    pub kind: String,
    pub state: String,
    pub payload: Value,
    pub status_message: Option<Value>,
    pub artifacts: Value,
    pub history: Value,
    pub idempotency_key: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

pub async fn insert_idempotent(store: &Store, row: &TaskRow) -> Result<TaskRow> {
    Ok(sqlx::query_as::<_, TaskRow>(
        r#"INSERT INTO a2a_tasks
             (id, context_id, agent_id, run_id, cycle, kind, state, payload, status_message,
              artifacts, history, idempotency_key, created_at, updated_at)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14)
           ON CONFLICT (context_id, kind, idempotency_key) DO UPDATE SET
             updated_at = a2a_tasks.updated_at
           RETURNING *"#,
    )
    .bind(row.id)
    .bind(row.context_id)
    .bind(row.agent_id)
    .bind(row.run_id)
    .bind(row.cycle)
    .bind(&row.kind)
    .bind(&row.state)
    .bind(&row.payload)
    .bind(&row.status_message)
    .bind(&row.artifacts)
    .bind(&row.history)
    .bind(&row.idempotency_key)
    .bind(row.created_at)
    .bind(row.updated_at)
    .fetch_one(store.pool())
    .await?)
}

/// A run's task of this kind under this (cycle-scoped) key, whatever its context.
/// The unique index is per context, and a resumed run re-plans its cycle into new
/// contexts, so the planner checks here before submitting.
pub async fn find_in_run(
    store: &Store,
    run_id: RunId,
    kind: &str,
    key: &str,
) -> Result<Option<TaskRow>> {
    Ok(sqlx::query_as::<_, TaskRow>(
        "SELECT * FROM a2a_tasks WHERE run_id=$1 AND kind=$2 AND idempotency_key=$3 \
         ORDER BY created_at LIMIT 1",
    )
    .bind(run_id)
    .bind(kind)
    .bind(key)
    .fetch_optional(store.pool())
    .await?)
}

pub async fn get(store: &Store, id: TaskId) -> Result<Option<TaskRow>> {
    Ok(
        sqlx::query_as::<_, TaskRow>("SELECT * FROM a2a_tasks WHERE id=$1")
            .bind(id)
            .fetch_optional(store.pool())
            .await?,
    )
}

/// Atomically claims the next submitted task of a live run, for any role or for one agent.
/// Reading documents, listing and testing scenarios comes first, then the oldest task: when model capacity is
/// scarce, exploratory work must not keep the listed scenarios waiting. Tasks of stopped, failed
/// or paused runs stay queued and untouched: stopping a run must stop its work.
pub async fn claim_next(store: &Store, agent_id: Option<AgentId>) -> Result<Option<TaskRow>> {
    Ok(sqlx::query_as::<_, TaskRow>(
        r#"UPDATE a2a_tasks SET state='working', updated_at=now()
           WHERE id = (
             SELECT id FROM a2a_tasks
             WHERE state='submitted' AND ($1::uuid IS NULL OR agent_id=$1)
               AND run_id NOT IN (SELECT id FROM runs WHERE state IN ('stopped','failed','paused'))
             ORDER BY kind IN ('ingest.document','inventory.scenarios','verify.claims') DESC, created_at LIMIT 1
             FOR UPDATE SKIP LOCKED
           )
           RETURNING *"#,
    )
    .bind(agent_id)
    .fetch_optional(store.pool())
    .await?)
}

pub async fn transition(
    store: &Store,
    id: TaskId,
    state_str: &str,
    status_message: Option<Value>,
    artifacts: Option<Value>,
) -> Result<Option<TaskRow>> {
    Ok(sqlx::query_as::<_, TaskRow>(
        r#"UPDATE a2a_tasks
           SET state=$2,
               status_message=COALESCE($3, status_message),
               artifacts=COALESCE($4, artifacts),
               updated_at=now()
           WHERE id=$1
           RETURNING *"#,
    )
    .bind(id)
    .bind(state_str)
    .bind(status_message)
    .bind(artifacts)
    .fetch_optional(store.pool())
    .await?)
}

/// Appends a tool-call or message entry to a task's JSONB `history` array.
pub async fn append_history(store: &Store, id: TaskId, entry: &Value) -> Result<()> {
    sqlx::query(
        "UPDATE a2a_tasks
         SET history = COALESCE(history, '[]'::jsonb) || jsonb_build_array($2),
             updated_at = now()
         WHERE id=$1",
    )
    .bind(id)
    .bind(entry)
    .execute(store.pool())
    .await?;
    Ok(())
}

/// Marks a working task as alive. Workers call this on a timer while they run a task,
/// so `requeue_stale_working` can tell a slow task from one whose worker died.
pub async fn touch_working(store: &Store, id: TaskId) -> Result<()> {
    sqlx::query("UPDATE a2a_tasks SET updated_at=now() WHERE id=$1 AND state='working'")
        .bind(id)
        .execute(store.pool())
        .await?;
    Ok(())
}

/// Puts a task back in the queue because its worker was told to stop. That is no fault of the task, so it
/// does not count as a lost worker.
pub async fn hand_back(store: &Store, id: TaskId) -> Result<()> {
    sqlx::query(
        r#"UPDATE a2a_tasks
           SET state='submitted', status_message=jsonb_build_object('requeued', 'worker_stopped'),
               history = (CASE WHEN jsonb_typeof(history)='array' THEN history ELSE '[]'::jsonb END)
                         || jsonb_build_array(jsonb_build_object('requeue','worker_stopped','at',now())),
               updated_at=now()
           WHERE id=$1 AND state='working'"#,
    )
    .bind(id)
    .execute(store.pool())
    .await?;
    Ok(())
}

/// Workers a task may lose before it is failed instead of requeued.
pub const MAX_WORKER_LOSSES: i64 = 3;

/// Hands working tasks untouched for `stale_secs` back to the queue: their worker
/// died (killed, OOM, restart) and nothing else would ever finish them. Each loss is
/// recorded in history; a task that has already lost `MAX_WORKER_LOSSES` workers is
/// failed, so a task that kills its worker cannot loop. Returns (requeued, failed).
pub async fn requeue_stale_working(store: &Store, stale_secs: i64) -> Result<(u64, u64)> {
    let states: Vec<(String,)> = sqlx::query_as(
        r#"WITH stale AS (
             SELECT id,
                    (SELECT count(*) FROM jsonb_array_elements(
                        CASE WHEN jsonb_typeof(history)='array' THEN history ELSE '[]'::jsonb END) e
                     WHERE e->>'requeue'='worker_lost') AS lost
             FROM a2a_tasks
             WHERE state='working' AND updated_at < now() - make_interval(secs => $1::double precision)
             FOR UPDATE SKIP LOCKED
           )
           UPDATE a2a_tasks t
           SET state = CASE WHEN stale.lost + 1 >= $2 THEN 'failed' ELSE 'submitted' END,
               history = (CASE WHEN jsonb_typeof(t.history)='array' THEN t.history ELSE '[]'::jsonb END)
                         || jsonb_build_array(jsonb_build_object('requeue','worker_lost','at',now())),
               status_message = CASE WHEN stale.lost + 1 >= $2
                   THEN jsonb_build_object('error', 'worker lost ' || (stale.lost + 1) || ' times')
                   ELSE jsonb_build_object('requeued', 'worker_lost') END,
               updated_at = now()
           FROM stale WHERE t.id = stale.id
           RETURNING t.state"#,
    )
    .bind(stale_secs)
    .bind(MAX_WORKER_LOSSES)
    .fetch_all(store.pool())
    .await?;
    let failed = states.iter().filter(|(s,)| s == "failed").count() as u64;
    Ok((states.len() as u64 - failed, failed))
}

pub async fn open_count_for_run(store: &Store, run_id: RunId) -> Result<i64> {
    let (n,): (i64,) = sqlx::query_as(
        "SELECT count(*) FROM a2a_tasks WHERE run_id=$1 AND state IN ('submitted','working','input-required','auth-required')",
    )
    .bind(run_id)
    .fetch_one(store.pool())
    .await?;
    Ok(n)
}

/// Open-task count plus the latest task update in the run: a fingerprint that
/// moves whenever a worker claims, requeues or finishes any task.
pub async fn activity_for_run(
    store: &Store,
    run_id: RunId,
) -> Result<(i64, Option<chrono::DateTime<chrono::Utc>>)> {
    Ok(sqlx::query_as(
        "SELECT count(*) FILTER (WHERE state IN ('submitted','working','input-required','auth-required')), max(updated_at) FROM a2a_tasks WHERE run_id=$1",
    )
    .bind(run_id)
    .fetch_one(store.pool())
    .await?)
}

pub async fn list_for_run(store: &Store, run_id: RunId, limit: i64) -> Result<Vec<TaskRow>> {
    Ok(sqlx::query_as::<_, TaskRow>(
        "SELECT * FROM a2a_tasks WHERE run_id=$1 ORDER BY created_at DESC LIMIT $2",
    )
    .bind(run_id)
    .bind(limit)
    .fetch_all(store.pool())
    .await?)
}

pub async fn list_recent(
    store: &Store,
    state: Option<&str>,
    limit: i64,
) -> Result<Vec<TaskRow>> {
    Ok(sqlx::query_as::<_, TaskRow>(
        "SELECT * FROM a2a_tasks WHERE ($1::text IS NULL OR state=$1) ORDER BY created_at DESC LIMIT $2",
    )
    .bind(state)
    .bind(limit)
    .fetch_all(store.pool())
    .await?)
}
