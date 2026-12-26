//! A2A HTTP server: well-known Agent Card, JSON-RPC endpoint, and SSE task stream.

use crate::card::AgentCard;
use crate::jsonrpc::{methods, JsonRpcError, JsonRpcRequest, JsonRpcResponse};
use crate::tasks::{self, NewTask, TaskRow};
use axum::{
    extract::{Path, Request, State},
    http::{header, StatusCode},
    middleware::{self, Next},
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse, Response,
    },
    routing::{get, post},
    Json, Router,
};
use serde_json::{json, Value};
use std::convert::Infallible;
use std::sync::Arc;
use t3rnel_power_testing_bus::Bus;
use t3rnel_power_testing_core::*;
use t3rnel_power_testing_store::Store;
use tokio_stream::wrappers::BroadcastStream;
use tokio_stream::StreamExt;

pub struct A2aState {
    pub store: Store,
    pub bus: Bus,
    pub card: AgentCard,
    pub role: AgentRole,
    pub dispatcher: Arc<tokio::sync::Mutex<Option<Arc<dyn TaskDispatcher>>>>,
}

#[async_trait::async_trait]
pub trait TaskDispatcher: Send + Sync {
    async fn dispatch(&self, state: Arc<A2aState>, task: TaskRow) -> Result<(), String>;
}

pub fn router(state: Arc<A2aState>) -> Router {
    router_with_bearer(state, None)
}

/// Mounts the A2A HTTP/SSE router with optional bearer authentication on RPC and stream routes.
pub fn router_with_bearer(state: Arc<A2aState>, bearer_token: Option<String>) -> Router {
    let protected = Router::new()
        .route("/a2a", post(rpc_handler))
        .route("/a2a/tasks/{id}/stream", get(task_stream))
        .with_state(state.clone())
        .layer(middleware::from_fn_with_state(
            Arc::new(bearer_token),
            bearer_guard,
        ));

    Router::new()
        .route("/.well-known/agent-card.json", get(card_handler))
        .with_state(state)
        .merge(protected)
}

async fn bearer_guard(
    State(expected): State<Arc<Option<String>>>,
    req: Request,
    next: Next,
) -> Response {
    let Some(secret) = expected.as_deref() else {
        return next.run(req).await;
    };
    let provided = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .map(str::trim)
        .unwrap_or("");
    if provided.is_empty() || !constant_time_eq(provided.as_bytes(), secret.as_bytes()) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "unauthorized A2A request" })),
        )
            .into_response();
    }
    next.run(req).await
}

async fn card_handler(State(s): State<Arc<A2aState>>) -> Json<AgentCard> {
    Json(s.card.clone())
}

async fn rpc_handler(
    State(s): State<Arc<A2aState>>,
    Json(req): Json<JsonRpcRequest>,
) -> (StatusCode, Json<JsonRpcResponse>) {
    let id = req.id.clone();
    let result = match req.method.as_str() {
        methods::MESSAGE_SEND => handle_message_send(Arc::clone(&s), req.params).await,
        methods::MESSAGE_STREAM => handle_message_stream(Arc::clone(&s), req.params).await,
        methods::TASKS_GET => handle_tasks_get(&s, req.params).await,
        methods::TASKS_LIST => handle_tasks_list(&s, req.params).await,
        methods::TASKS_RESUBSCRIBE => handle_tasks_resubscribe(&s, req.params).await,
        methods::TASKS_CANCEL => handle_tasks_cancel(&s, req.params).await,
        methods::AGENT_CARD => Ok(json!(s.card)),
        other => Err(JsonRpcError::method_not_found(other)),
    };
    match result {
        Ok(v) => (StatusCode::OK, Json(JsonRpcResponse::ok(id, v))),
        Err(e) => (StatusCode::OK, Json(JsonRpcResponse::err(id, e))),
    }
}

async fn handle_message_send(s: Arc<A2aState>, params: Value) -> Result<Value, JsonRpcError> {
    let msg = params.get("message").cloned().unwrap_or(Value::Null);
    let parts = msg
        .get("parts")
        .and_then(|p| p.as_array())
        .cloned()
        .unwrap_or_default();
    let explicit_run_id = params
        .get("runId")
        .and_then(|v| v.as_str())
        .and_then(|raw| RunId::parse(raw).ok());
    let cycle = params.get("cycle").and_then(|v| v.as_i64()).unwrap_or(0) as i32;

    let structured_env: Option<TaskEnvelope> = parts
        .iter()
        .find_map(|p| p.get("data").cloned())
        .and_then(|d| serde_json::from_value(d).ok());

    let plain_text = extract_message_text(&parts, &msg, &params);

    if structured_env.is_none() {
        let steer_only = params
            .get("steer")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
            || params
                .get("mode")
                .and_then(|v| v.as_str())
                .is_some_and(|m| m.eq_ignore_ascii_case("steer"));
        if steer_only {
            let text = plain_text
                .filter(|t| !t.is_empty())
                .ok_or_else(|| JsonRpcError::invalid_params("steer requires non-empty text"))?;
            let run_id = explicit_run_id.ok_or_else(|| {
                JsonRpcError::invalid_params("steer mode requires valid runId")
            })?;
            let role_target = params.get("role").and_then(|v| v.as_str());
            let mut ev = EventEnvelope::new(
                run_id,
                cycle.max(0) as u32,
                EventKind::OperatorSteer,
                s.role,
            )
            .with_payload(json!({
                "message": text,
                "role": role_target,
                "source": "a2a",
            }));
            s.bus
                .publish(&mut ev)
                .await
                .map_err(|e| JsonRpcError::internal(e.to_string()))?;
            return Ok(json!({
                "ok": true,
                "steered": true,
                "runId": run_id,
                "seq": ev.seq,
                "message": text,
            }));
        }
    }

    let envelope = match structured_env {
        Some(env) => env,
        None => {
            let text = plain_text.filter(|t| !t.is_empty()).ok_or_else(|| {
                JsonRpcError::invalid_params("missing task envelope or text in message parts")
            })?;
            build_text_task_envelope(&params, text)
        }
    };

    let context_id = params
        .get("contextId")
        .and_then(|v| v.as_str())
        .and_then(|raw| ContextId::parse(raw).ok())
        .unwrap_or_default();
    let run_id = explicit_run_id.unwrap_or_default();
    let agent_id = params
        .get("agentId")
        .and_then(|v| v.as_str())
        .and_then(|raw| AgentId::parse(raw).ok())
        .unwrap_or_default();

    let payload = serde_json::to_value(&envelope.payload).unwrap_or(Value::Null);
    let key = format!(
        "{}:{}",
        envelope.kind.as_str(),
        params.get("idempotencyKey").and_then(|v| v.as_str()).unwrap_or("")
    );
    let task = tasks::submit(
        &s.store,
        &NewTask {
            context_id,
            agent_id,
            run_id,
            cycle,
            kind: envelope.kind.clone(),
            payload,
            key,
        },
    )
    .await?;

    let mut ev = EventEnvelope::new(run_id, cycle.max(0) as u32, EventKind::TaskSubmitted, s.role)
        .with_context(context_id)
        .with_payload(json!({
            "task_id": task.id,
            "kind": task.kind,
            "agent_id": agent_id,
        }));
    let _ = s.bus.publish(&mut ev).await;

    if let Some(d) = s.dispatcher.lock().await.clone() {
        let state = Arc::clone(&s);
        let t = task.clone();
        tokio::spawn(async move {
            if let Err(e) = d.dispatch(state, t).await {
                tracing::warn!("task dispatch failed: {}", e);
            }
        });
    }

    Ok(task_to_json(&task))
}

async fn handle_message_stream(s: Arc<A2aState>, params: Value) -> Result<Value, JsonRpcError> {
    let mut val = handle_message_send(s, params).await?;
    if let (Some(id), Some(obj)) = (
        val.get("id").and_then(|v| v.as_str()).map(String::from),
        val.as_object_mut(),
    ) {
        obj.insert("streamUrl".into(), json!(format!("/a2a/tasks/{id}/stream")));
    }
    Ok(val)
}

async fn handle_tasks_get(s: &A2aState, params: Value) -> Result<Value, JsonRpcError> {
    let id = params
        .get("id")
        .and_then(|v| v.as_str())
        .and_then(|raw| TaskId::parse(raw).ok())
        .ok_or_else(|| JsonRpcError::invalid_params("id required"))?;
    let task = tasks::get(&s.store, id)
        .await?
        .ok_or_else(|| JsonRpcError::not_found("task not found"))?;
    Ok(task_to_json(&task))
}

async fn handle_tasks_list(s: &A2aState, params: Value) -> Result<Value, JsonRpcError> {
    let limit = params
        .get("limit")
        .and_then(|v| v.as_i64())
        .unwrap_or(50)
        .clamp(1, 200);
    let rows = if let Some(raw_rid) = params.get("runId").and_then(|v| v.as_str()) {
        let rid =
            RunId::parse(raw_rid).map_err(|_| JsonRpcError::invalid_params("invalid runId"))?;
        t3rnel_power_testing_store::tasks::list_for_run(&s.store, rid, limit)
            .await
            .map_err(|e| JsonRpcError::internal(e.to_string()))?
    } else {
        let state_filter = params
            .get("state")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|v| !v.is_empty());
        t3rnel_power_testing_store::tasks::list_recent(&s.store, state_filter, limit)
            .await
            .map_err(|e| JsonRpcError::internal(e.to_string()))?
    };
    let tasks_json: Vec<Value> = rows.iter().map(task_to_json).collect();
    Ok(json!({ "tasks": tasks_json, "count": tasks_json.len() }))
}

fn extract_message_text(parts: &[Value], msg: &Value, params: &Value) -> Option<String> {
    let part_texts: Vec<String> = parts
        .iter()
        .filter_map(|p| p.get("text").and_then(|v| v.as_str()))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect();
    if !part_texts.is_empty() {
        return Some(part_texts.join("\n"));
    }
    msg.get("text")
        .or_else(|| params.get("text"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

fn build_text_task_envelope(params: &Value, text: String) -> TaskEnvelope {
    let surface = params
        .get("surfaceId")
        .and_then(|v| v.as_str())
        .and_then(|s| SurfaceId::parse(s).ok());
    if surface.is_some() || params.get("goal").is_some() {
        return TaskEnvelope {
            kind: TaskKind::DriveGoal,
            payload: TaskPayload::DriveGoal {
                goal: text,
                constraints: vec![],
                max_steps: params
                    .get("maxSteps")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(16) as u32,
                persona: params
                    .get("persona")
                    .and_then(|v| v.as_str())
                    .map(String::from),
                surface,
                context_id: ContextId::new(),
            },
        };
    }
    TaskEnvelope {
        kind: TaskKind::Assist,
        payload: TaskPayload::Assist {
            request: text,
            context_refs: vec![],
        },
    }
}

async fn handle_tasks_resubscribe(s: &A2aState, params: Value) -> Result<Value, JsonRpcError> {
    let mut val = handle_tasks_get(s, params).await?;
    if let (Some(id), Some(obj)) = (
        val.get("id").and_then(|v| v.as_str()).map(String::from),
        val.as_object_mut(),
    ) {
        obj.insert("streamUrl".into(), json!(format!("/a2a/tasks/{id}/stream")));
    }
    Ok(val)
}

async fn handle_tasks_cancel(s: &A2aState, params: Value) -> Result<Value, JsonRpcError> {
    let id = params
        .get("id")
        .and_then(|v| v.as_str())
        .and_then(|raw| TaskId::parse(raw).ok())
        .ok_or_else(|| JsonRpcError::invalid_params("id required"))?;
    let task = tasks::cancel(&s.store, id).await?;
    Ok(task_to_json(&task))
}

async fn task_stream(
    State(s): State<Arc<A2aState>>,
    Path(id): Path<String>,
) -> Sse<impl tokio_stream::Stream<Item = Result<Event, Infallible>>> {
    let task_id = TaskId::parse(&id).ok().map(|t| t.to_string());
    let rx = s.bus.subscribe();
    let stream = BroadcastStream::new(rx).filter_map(move |ev| {
        let ev = ev.ok()?;
        let matches = ev
            .payload
            .get("task_id")
            .and_then(|v| v.as_str())
            .is_some_and(|raw| task_id.as_deref() == Some(raw));
        if !matches {
            return None;
        }
        let data = serde_json::to_string(&ev).unwrap_or_default();
        Some(Ok::<_, Infallible>(Event::default().data(data)))
    });
    Sse::new(stream).keep_alive(KeepAlive::default())
}

fn task_to_json(t: &TaskRow) -> Value {
    json!({
        "id": t.id.to_string(),
        "contextId": t.context_id.to_string(),
        "status": {
            "state": t.state,
            "message": t.status_message,
        },
        "artifacts": t.artifacts,
        "history": t.history,
        "metadata": { "kind": t.kind, "cycle": t.cycle },
        "createdAt": t.created_at,
        "updatedAt": t.updated_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a2a_router_serves_card_validates_rpc_and_enforces_optional_bearer_auth() {
        let store = Store::connect_lazy("postgres://127.0.0.1:5432/t3pt").unwrap();
        let bus = Bus::new(store.clone());
        let state = Arc::new(A2aState {
            store,
            bus,
            card: AgentCard::for_role(
                AgentRole::Conductor,
                "t3pt-conductor",
                "Conductor agent",
                vec![],
            ),
            role: AgentRole::Conductor,
            dispatcher: Default::default(),
        });
        let app = router_with_bearer(state, Some("a2a-secret-token".into()));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let client = reqwest::Client::new();
        let base = format!("http://{addr}");

        let card_resp = client
            .get(format!("{base}/.well-known/agent-card.json"))
            .send()
            .await
            .unwrap();
        assert_eq!(card_resp.status(), StatusCode::OK);
        let card_json: Value = card_resp.json().await.unwrap();
        assert_eq!(card_json["name"], "t3pt-conductor");

        let unauth_rpc = client
            .post(format!("{base}/a2a"))
            .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": methods::AGENT_CARD, "params": {} }))
            .send()
            .await
            .unwrap();
        assert_eq!(unauth_rpc.status(), StatusCode::UNAUTHORIZED);

        let auth_rpc = client
            .post(format!("{base}/a2a"))
            .bearer_auth("a2a-secret-token")
            .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": methods::AGENT_CARD, "params": {} }))
            .send()
            .await
            .unwrap();
        assert_eq!(auth_rpc.status(), StatusCode::OK);
        let auth_body: Value = auth_rpc.json().await.unwrap();
        assert_eq!(auth_body["result"]["name"], "t3pt-conductor");

        let missing_params: Value = client
            .post(format!("{base}/a2a"))
            .bearer_auth("a2a-secret-token")
            .json(&json!({ "jsonrpc": "2.0", "id": 2, "method": methods::MESSAGE_STREAM, "params": {} }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(missing_params["error"]["code"], -32602);

        let unknown_method: Value = client
            .post(format!("{base}/a2a"))
            .bearer_auth("a2a-secret-token")
            .json(&json!({ "jsonrpc": "2.0", "id": 3, "method": "does/not/exist", "params": {} }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(unknown_method["error"]["code"], -32601);

        let bad_list: Value = client
            .post(format!("{base}/a2a"))
            .bearer_auth("a2a-secret-token")
            .json(&json!({ "jsonrpc": "2.0", "id": 4, "method": methods::TASKS_LIST, "params": { "runId": "not-a-uuid" } }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(bad_list["error"]["code"], -32602);

        let env = build_text_task_envelope(&json!({"surfaceId": SurfaceId::new().to_string()}), "check provider ui".into());
        assert_eq!(env.kind, TaskKind::DriveGoal);
        let assist_env = build_text_task_envelope(&json!({}), "summarize run".into());
        assert_eq!(assist_env.kind, TaskKind::Assist);

        srv.abort();
    }
}
