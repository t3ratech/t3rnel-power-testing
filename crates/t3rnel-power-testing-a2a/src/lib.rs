//! A2A surface: Agent Cards, JSON-RPC 2.0, durable tasks, SSE streaming.

pub mod card;
pub mod jsonrpc;
pub mod server;
pub mod tasks;

pub use card::*;
pub use jsonrpc::*;
pub use server::*;
pub use tasks::*;

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use serde_json::json;
    use t3rnel_power_testing_core::{AgentId, AgentRole, ContextId, RunId, TaskId, TaskKind, TaskState};

    #[test]
    fn agent_card_and_jsonrpc_envelopes_serialize_cleanly() {
        let card = AgentCard::for_role(
            AgentRole::Judge,
            "t3pt-judge",
            "Reproduces candidate defects",
            vec![],
        );
        assert_eq!(card.name, "t3pt-judge");
        assert!(card.capabilities.streaming);
        assert!(!card.skills.is_empty());

        let err_resp = JsonRpcResponse::err(Some(json!(7)), JsonRpcError::method_not_found("bad"));
        assert!(err_resp.result.is_none());
        assert_eq!(err_resp.error.as_ref().unwrap().code, -32601);

        let row = TaskRow {
            id: TaskId::new(),
            context_id: ContextId::new(),
            agent_id: AgentId::new(),
            run_id: RunId::new(),
            cycle: 1,
            kind: "explore_surface".into(),
            state: "working".into(),
            payload: json!({}),
            status_message: None,
            artifacts: json!([]),
            history: json!([]),
            idempotency_key: "k1".into(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        assert_eq!(row_state_enum(&row), TaskState::Working);
        assert_eq!(row_kind_enum(&row), Some(TaskKind::ExploreSurface));
    }
}
