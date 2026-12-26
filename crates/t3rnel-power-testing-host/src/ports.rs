//! Host service ports decoupling adapters across hosting tiers.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use t3rnel_power_testing_core::{ActionClass, EnvironmentTag, InboxId, ProjectId, RunId};

pub use t3rnel_power_testing_llm::LlmProvider;

#[async_trait]
pub trait RequestBroker: Send + Sync {
    async fn request(&self, req: BrokeredRequest) -> Result<BrokeredResponse, BrokerError>;
    async fn health(&self) -> Result<(), BrokerError>;
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrokeredRequest {
    pub method: String,
    pub url: String,
    pub headers: std::collections::BTreeMap<String, String>,
    pub body: Option<Vec<u8>>,
    pub persona: Option<String>,
    pub class: ActionClass,
    pub env: EnvironmentTag,
}

#[derive(Debug, Clone)]
pub struct BrokeredResponse {
    pub status: u16,
    pub headers: std::collections::BTreeMap<String, String>,
    pub body: Vec<u8>,
    pub duration_ms: u64,
}

#[derive(Debug, thiserror::Error)]
pub enum BrokerError {
    #[error("denied: {0}")]
    Denied(String),
    #[error("transport: {0}")]
    Transport(String),
    #[error("backend: {0}")]
    Backend(String),
}

#[async_trait]
pub trait OperatorInbox: Send + Sync {
    async fn ask(&self, q: InboxQuestion) -> Result<InboxId, InboxError>;
    async fn wait_answer(&self, id: InboxId, timeout: std::time::Duration) -> Result<Option<String>, InboxError>;
    async fn open(&self) -> Result<Vec<InboxQuestion>, InboxError>;
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InboxQuestion {
    pub id: InboxId,
    pub project_id: ProjectId,
    pub run_id: Option<RunId>,
    pub question: String,
    pub options: Vec<String>,
    pub blocking: bool,
    pub context_refs: Vec<String>,
    pub asked_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, thiserror::Error)]
pub enum InboxError {
    #[error("backend: {0}")]
    Backend(String),
    #[error("timeout")]
    Timeout,
}

#[async_trait]
pub trait Scheduler: Send + Sync {
    async fn schedule_once(&self, at: chrono::DateTime<chrono::Utc>, task: ScheduledTask) -> Result<String, ScheduleError>;
    async fn schedule_interval(&self, every: std::time::Duration, task: ScheduledTask) -> Result<String, ScheduleError>;
    async fn cancel(&self, id: &str) -> Result<(), ScheduleError>;
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScheduledTask {
    pub kind: String,
    pub payload: serde_json::Value,
}

#[derive(Debug, thiserror::Error)]
pub enum ScheduleError {
    #[error("backend: {0}")]
    Backend(String),
}

#[async_trait]
pub trait KnowledgeSink: Send + Sync {
    async fn put(&self, entry: KnowledgeWrite) -> Result<(), SinkError>;
    async fn search(&self, query: &str, limit: usize) -> Result<Vec<KnowledgeHit>, SinkError>;
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KnowledgeWrite {
    pub kind: String,
    pub title: String,
    pub body: String,
    pub tags: Vec<String>,
    pub confidence: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KnowledgeHit {
    pub title: String,
    pub body: String,
    pub score: f32,
}

#[derive(Debug, thiserror::Error)]
pub enum SinkError {
    #[error("backend: {0}")]
    Backend(String),
}
