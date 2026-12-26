//! Operator chat thread and slash-command endpoints.

use crate::state::{ApiError, ApiState};
use axum::{
    extract::{Path, Query, State},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use t3rnel_power_testing_agent::{role_card, system_prompt_for};
use t3rnel_power_testing_core::*;
use t3rnel_power_testing_host::resolve_llm;
use t3rnel_power_testing_llm::{ChatMessage, ChatRequest};
use t3rnel_power_testing_store::{self as store};
use utoipa::ToSchema;

#[derive(Deserialize)]
pub struct ChatThreadQuery {
    #[serde(default)]
    pub project_id: Option<String>,
}

#[derive(Deserialize, ToSchema)]
pub struct CreateChatThread {
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub run_id: Option<String>,
    #[serde(default = "default_thread_title")]
    pub title: String,
}

fn default_thread_title() -> String {
    "Operator session".into()
}

#[derive(Deserialize, ToSchema)]
pub struct PostChatMessage {
    pub body: String,
    #[serde(default)]
    pub role_target: Option<String>,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub run_id: Option<String>,
}

#[utoipa::path(
    get,
    path = "/api/v1/chat/threads",
    tag = "chat",
    responses((status = 200, description = "Chat threads"))
)]
pub async fn list_chat_threads(
    State(s): State<ApiState>,
    Query(q): Query<ChatThreadQuery>,
) -> Result<Json<Value>, ApiError> {
    let pid = q
        .project_id
        .as_deref()
        .filter(|v| !v.is_empty())
        .map(ProjectId::parse)
        .transpose()
        .map_err(|_| ApiError::bad("bad project_id"))?;
    let threads = store::chat::list_threads(&s.store, pid).await?;
    Ok(Json(json!({ "threads": threads })))
}

#[utoipa::path(
    post,
    path = "/api/v1/chat/threads",
    tag = "chat",
    request_body = CreateChatThread,
    responses((status = 200, description = "Chat thread created"))
)]
pub async fn create_chat_thread(
    State(s): State<ApiState>,
    Json(b): Json<CreateChatThread>,
) -> Result<Json<Value>, ApiError> {
    let pid = b
        .project_id
        .as_deref()
        .filter(|v| !v.is_empty())
        .map(ProjectId::parse)
        .transpose()
        .map_err(|_| ApiError::bad("bad project_id"))?;
    let rid = b
        .run_id
        .as_deref()
        .filter(|v| !v.is_empty())
        .map(RunId::parse)
        .transpose()
        .map_err(|_| ApiError::bad("bad run_id"))?;
    let thread = store::chat::create_thread(&s.store, pid, rid, b.title.trim()).await?;
    Ok(Json(json!({ "thread": thread })))
}

#[utoipa::path(
    get,
    path = "/api/v1/chat/threads/{id}/messages",
    tag = "chat",
    params(("id" = String, Path, description = "Thread ID")),
    responses((status = 200, description = "Chat messages"))
)]
pub async fn list_chat_messages(
    State(s): State<ApiState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let tid = ThreadId::parse(&id).map_err(|_| ApiError::bad("bad thread id"))?;
    let messages = store::chat::list_messages(&s.store, tid).await?;
    Ok(Json(json!({ "messages": messages })))
}

#[utoipa::path(
    post,
    path = "/api/v1/chat/threads/{id}/messages",
    tag = "chat",
    params(("id" = String, Path, description = "Thread ID")),
    request_body = PostChatMessage,
    responses((status = 200, description = "Posted message and assistant reply"))
)]
pub async fn post_chat_message(
    State(s): State<ApiState>,
    Path(id): Path<String>,
    Json(b): Json<PostChatMessage>,
) -> Result<Json<Value>, ApiError> {
    let tid = ThreadId::parse(&id).map_err(|_| ApiError::bad("bad thread id"))?;
    let text = b.body.trim();
    if text.is_empty() {
        return Err(ApiError::bad("message body required"));
    }

    let user_msg = store::chat::append_message(
        &s.store,
        tid,
        "user",
        text,
        &json!({ "target": b.role_target }),
    )
    .await?;

    let pid = b
        .project_id
        .as_deref()
        .filter(|v| !v.is_empty())
        .and_then(|v| ProjectId::parse(v).ok());
    let rid = b
        .run_id
        .as_deref()
        .filter(|v| !v.is_empty())
        .and_then(|v| RunId::parse(v).ok());

    let reply_text = handle_chat_turn(&s, tid, text, b.role_target.as_deref(), pid, rid).await?;
    let assistant_msg = store::chat::append_message(
        &s.store,
        tid,
        b.role_target.as_deref().unwrap_or("conductor"),
        &reply_text,
        &json!({}),
    )
    .await?;

    Ok(Json(json!({
        "user_message": user_msg,
        "assistant_message": assistant_msg,
    })))
}

async fn handle_chat_turn(
    s: &ApiState,
    tid: ThreadId,
    text: &str,
    role_target: Option<&str>,
    pid: Option<ProjectId>,
    rid: Option<RunId>,
) -> anyhow::Result<String> {
    if text.starts_with('/') {
        return handle_slash_command(s, text, pid, rid).await;
    }

    if let Some(run_id) = rid {
        if let Ok(Some(run)) = store::runs::get(&s.store, run_id).await {
            if matches!(
                run.state_enum(),
                RunState::Preflight | RunState::Mapping | RunState::Running | RunState::Paused
            ) {
                let target_role = role_target.and_then(AgentRole::parse).map(|r| r.as_str());
                let _ = s
                    .bus
                    .emit(
                        run_id,
                        run.cycle.max(0) as u32,
                        EventKind::OperatorSteer,
                        AgentRole::Conductor,
                        json!({
                            "message": text,
                            "role": target_role,
                            "source": "chat",
                            "thread_id": tid,
                        }),
                    )
                    .await;
            }
        }
    }

    let cfg = s.config.read().await.clone();
    let role = role_target
        .and_then(AgentRole::parse)
        .unwrap_or(AgentRole::Conductor);
    if let Ok(llm) = resolve_llm(&cfg, &s.store).await {
        let history = store::chat::list_messages(&s.store, tid).await?;
        let mut msgs = vec![ChatMessage::system(system_prompt_for(role))];
        for m in history.into_iter().rev().take(12).collect::<Vec<_>>().into_iter().rev() {
            if m.role == "user" {
                msgs.push(ChatMessage::user(m.body));
            } else {
                msgs.push(ChatMessage::assistant_text(m.body));
            }
        }
        let req = ChatRequest {
            messages: msgs,
            tools: vec![],
            tier: role.model_tier(),
            json_mode: false,
            temperature: Some(0.3),
            max_tokens: Some(800),
            hints: Default::default(),
        };
        return match llm.chat(req).await {
            Ok(resp) => Ok(resp.message.content.as_text()),
            Err(e) => Ok(format!("Configured LLM provider ({}) returned an error: {}", llm.name(), e)),
        };
    }

    let card = role_card(role);
    Ok(format!(
        "[{}] {} — Live DB backend: {}. No LLM API key is configured yet. Add an OpenAI/OpenRouter/T3rnel key in Settings -> Secrets Vault or run slash commands (/help, /status, /probes, /claims, /findings, /run <name>).",
        card.title,
        card.summary,
        s.store.backend_label()
    ))
}

async fn handle_slash_command(
    s: &ApiState,
    text: &str,
    pid: Option<ProjectId>,
    rid: Option<RunId>,
) -> anyhow::Result<String> {
    let mut parts = text.split_whitespace();
    let cmd = parts.next().unwrap_or("");
    let rest = parts.collect::<Vec<_>>().join(" ");
    match cmd {
        "/help" => Ok(
            "Commands: /status, /db, /probes, /claims, /findings, /gate, /run <name>, /pause, /stop"
                .into(),
        ),
        "/db" => Ok(format!(
            "Database backend: {} (pooled: {}, healthy: {})",
            s.store.backend_label(),
            s.store.pooled,
            s.store.health().await.is_ok()
        )),
        "/probes" => {
            let probes = t3rnel_power_testing_gateway::probe_environment().await;
            let lines: Vec<String> = probes
                .into_iter()
                .map(|p| {
                    format!(
                        "- {}: {} ({})",
                        p.name,
                        if p.available { "ready" } else { "unavailable" },
                        p.detail
                    )
                })
                .collect();
            Ok(format!("Driver environment probes:\n{}", lines.join("\n")))
        }
        "/status" => {
            let projects = store::projects::list(&s.store).await?;
            let runs = store::runs::list_recent(&s.store, 5).await?;
            let inbox = store::inbox::list(&s.store, pid, Some("open")).await?;
            Ok(format!(
                "Backend: {} | Projects: {} | Recent runs: {} | Open inbox items: {}",
                s.store.backend_label(),
                projects.len(),
                runs.len(),
                inbox.len()
            ))
        }
        "/claims" => {
            let Some(project_id) = pid else {
                return Ok("Select a project first to inspect claims.".into());
            };
            let rollup = store::claims::rollup(&s.store, project_id).await?;
            Ok(format!("Claims rollup: {}", rollup))
        }
        "/findings" => {
            let Some(project_id) = pid else {
                return Ok("Select a project first to inspect findings.".into());
            };
            let rows = store::findings::for_project(&s.store, project_id, None).await?;
            if rows.is_empty() {
                return Ok("No findings recorded for the active project yet.".into());
            }
            let lines: Vec<String> = rows
                .iter()
                .take(8)
                .map(|f| format!("- [{} / {}] {}", f.severity.as_str(), f.status.as_str(), f.title))
                .collect();
            Ok(format!("Recent findings ({} total):\n{}", rows.len(), lines.join("\n")))
        }
        "/gate" => {
            let Some(run_id) = rid else {
                return Ok("Select an active run first to check its release gate.".into());
            };
            if let Some(g) = store::gates::latest_for_run(&s.store, run_id).await? {
                Ok(format!(
                    "Latest gate (cycle {}): passed={} | reasons={}",
                    g.cycle, g.passed, g.reasons
                ))
            } else {
                Ok("No gate evaluation persisted for this run yet.".into())
            }
        }
        "/run" => {
            let Some(project_id) = pid else {
                return Ok("Select a project first before launching a run.".into());
            };
            let name = if rest.is_empty() {
                format!("chat-run-{}", chrono::Utc::now().format("%H%M%S"))
            } else {
                rest
            };
            let row = store::runs::create(
                &s.store,
                &store::NewRun {
                    project_id,
                    name,
                    max_cycles: 12,
                    config: json!({"source": "chat"}),
                },
            )
            .await?;
            if let Some(l) = &s.launcher {
                l.launch(row.id, project_id).await?;
                Ok(format!("Launched run {} ({}).", row.name, row.id))
            } else {
                Ok(format!("Created draft run {} ({}).", row.name, row.id))
            }
        }
        "/pause" => {
            let Some(run_id) = rid else {
                return Ok("No active run selected to pause.".into());
            };
            store::runs::set_state(&s.store, run_id, RunState::Paused, None).await?;
            Ok(format!("Run {} paused.", run_id))
        }
        "/stop" => {
            let Some(run_id) = rid else {
                return Ok("No active run selected to stop.".into());
            };
            store::runs::set_state(&s.store, run_id, RunState::Stopped, None).await?;
            Ok(format!("Run {} stopped.", run_id))
        }
        other => Ok(format!("Unknown command '{}'. Try /help.", other)),
    }
}
