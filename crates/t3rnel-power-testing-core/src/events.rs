//! Append-only blackboard event envelope. Artefacts travel by content hash reference.

use crate::enums::{AgentRole, EventKind};
use crate::ids::*;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// Reference to a content-addressed stored artefact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ArtefactRef {
    pub role: String,
    pub sha512: String,
    pub bytes: u64,
    pub mime: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// Actor emitting an event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct EventActor {
    pub agent: AgentRole,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_instance: Option<AgentId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persona: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface: Option<String>,
}

/// Append-only event envelope.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct EventEnvelope {
    pub id: EventId,
    pub run_id: RunId,
    pub cycle: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_id: Option<ContextId>,
    #[serde(default)]
    pub seq: i64,
    pub kind: EventKind,
    pub actor: EventActor,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub causation_id: Option<EventId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correlation_id: Option<String>,
    pub ts_wall: DateTime<Utc>,
    #[serde(default)]
    pub ts_mono_ms: u64,
    #[serde(default)]
    pub payload: Value,
    #[serde(default)]
    pub artefacts: Vec<ArtefactRef>,
    #[serde(default = "default_schema")]
    pub schema: u32,
    /// Optional SHA-512 hash-chain link over previous event hash + canonical fields.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash_chain: Option<String>,
}

fn default_schema() -> u32 {
    1
}

impl EventEnvelope {
    pub fn new(run_id: RunId, cycle: u32, kind: EventKind, agent: AgentRole) -> Self {
        Self {
            id: EventId::new(),
            run_id,
            cycle,
            context_id: None,
            seq: 0,
            kind,
            actor: EventActor {
                agent,
                agent_instance: None,
                persona: None,
                surface: None,
            },
            causation_id: None,
            correlation_id: None,
            ts_wall: Utc::now(),
            ts_mono_ms: 0,
            payload: Value::Null,
            artefacts: Vec::new(),
            schema: 1,
            hash_chain: None,
        }
    }

    pub fn with_context(mut self, ctx: ContextId) -> Self {
        self.context_id = Some(ctx);
        self
    }

    pub fn with_payload(mut self, payload: Value) -> Self {
        self.payload = payload;
        self
    }

    pub fn with_artefacts(mut self, artefacts: Vec<ArtefactRef>) -> Self {
        self.artefacts = artefacts;
        self
    }

    pub fn with_causation(mut self, id: EventId) -> Self {
        self.causation_id = Some(id);
        self
    }

    /// Computes SHA-512 chain digest linking `prev_hash` with this event.
    pub fn compute_chain_hash(&self, prev_hash: &str) -> String {
        use sha2::Digest;
        let mut h = sha2::Sha512::new();
        h.update(prev_hash.as_bytes());
        h.update(b"|");
        h.update(self.run_id.to_string().as_bytes());
        h.update(b"|");
        h.update(self.seq.to_le_bytes());
        h.update(b"|");
        h.update(self.kind.as_str().as_bytes());
        h.update(b"|");
        h.update(self.id.to_string().as_bytes());
        h.update(b"|");
        h.update(serde_json::to_vec(&self.payload).unwrap_or_default());
        hex::encode(h.finalize())
    }

    /// Deterministic structural hash for idempotent task deduplication.
    pub fn idempotency_key(&self, kind: &str, key: &str) -> String {
        use sha2::Digest;
        let mut h = sha2::Sha512::new();
        h.update(self.context_id.map(|c| c.to_string()).unwrap_or_default().as_bytes());
        h.update(b"|");
        h.update(kind.as_bytes());
        h.update(b"|");
        h.update(key.as_bytes());
        hex::encode(&h.finalize()[..32])
    }
}

/// Resumable subscription position.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cursor {
    pub run_id: RunId,
    pub seq: i64,
}

/// Filter for event subscriptions.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EventFilter {
    pub run_id: Option<RunId>,
    pub context_id: Option<ContextId>,
    pub kinds: Option<Vec<EventKind>>,
    pub after_seq: Option<i64>,
}

pub fn payload_map(pairs: &[(&str, Value)]) -> Value {
    let mut m = serde_json::Map::new();
    for (k, v) in pairs {
        m.insert((*k).to_string(), v.clone());
    }
    Value::Object(m)
}

pub fn payload_to_map(v: &Value) -> BTreeMap<String, Value> {
    match v {
        Value::Object(m) => m.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        _ => BTreeMap::new(),
    }
}
