//! Task lifecycle backed by `t3rnel-power-testing-store`.

use crate::jsonrpc::JsonRpcError;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use t3rnel_power_testing_core::*;
use t3rnel_power_testing_store::{self as store, Store};

pub use store::tasks::TaskRow;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewTask {
    pub context_id: ContextId,
    pub agent_id: AgentId,
    pub run_id: RunId,
    #[serde(default)]
    pub cycle: i32,
    pub kind: TaskKind,
    pub payload: Value,
    pub key: String,
}

pub fn row_state_enum(row: &TaskRow) -> TaskState {
    serde_json::from_value(Value::String(row.state.clone())).unwrap_or(TaskState::Submitted)
}

pub fn row_kind_enum(row: &TaskRow) -> Option<TaskKind> {
    TaskKind::parse(&row.kind)
}

/// Create or return an existing task for the idempotency key `(context, kind, key)`.
pub async fn submit(store: &Store, t: &NewTask) -> Result<TaskRow, JsonRpcError> {
    let now = Utc::now();
    let row = TaskRow {
        id: TaskId::new(),
        context_id: t.context_id,
        agent_id: t.agent_id,
        run_id: t.run_id,
        cycle: t.cycle,
        kind: t.kind.as_str().to_string(),
        state: "submitted".to_string(),
        payload: t.payload.clone(),
        status_message: None,
        artifacts: Value::Array(vec![]),
        history: Value::Array(vec![]),
        idempotency_key: t.key.clone(),
        created_at: now,
        updated_at: now,
    };
    store::tasks::insert_idempotent(store, &row)
        .await
        .map_err(|e| JsonRpcError::internal(e.to_string()))
}

pub async fn get(store: &Store, id: TaskId) -> Result<Option<TaskRow>, JsonRpcError> {
    store::tasks::get(store, id)
        .await
        .map_err(|e| JsonRpcError::internal(e.to_string()))
}

pub async fn transition(
    store: &Store,
    id: TaskId,
    state: TaskState,
    status_message: Option<Value>,
) -> Result<TaskRow, JsonRpcError> {
    let new_state = serde_json::to_value(state)
        .ok()
        .and_then(|v| v.as_str().map(String::from))
        .unwrap_or_else(|| "submitted".into());
    store::tasks::transition(store, id, &new_state, status_message, None)
        .await
        .map_err(|e| JsonRpcError::internal(e.to_string()))?
        .ok_or_else(|| JsonRpcError::not_found("task not found"))
}

pub async fn cancel(store: &Store, id: TaskId) -> Result<TaskRow, JsonRpcError> {
    let row = get(store, id)
        .await?
        .ok_or_else(|| JsonRpcError::not_found("task not found"))?;
    if matches!(
        row_state_enum(&row),
        TaskState::Completed | TaskState::Failed | TaskState::Canceled
    ) {
        return Ok(row);
    }
    transition(
        store,
        id,
        TaskState::Canceled,
        Some(serde_json::json!({ "note": "canceled" })),
    )
    .await
}
