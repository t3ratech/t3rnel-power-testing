//! Tier-2 plugin adapters backed by `plugin_sdk::HostServices`.

use crate::plugin_sdk::wire::{HttpRequestSpec, Notification, ScheduledJob};
use crate::plugin_sdk::HostServices;
use crate::ports::*;
use t3rnel_power_testing_core::InboxId;
use async_trait::async_trait;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;

pub struct PluginBroker<H: HostServices> {
    host: Arc<H>,
}

impl<H: HostServices> PluginBroker<H> {
    pub fn new(host: Arc<H>) -> Self {
        Self { host }
    }
}

#[async_trait]
impl<H: HostServices> RequestBroker for PluginBroker<H> {
    async fn request(&self, req: BrokeredRequest) -> Result<BrokeredResponse, BrokerError> {
        let start = std::time::Instant::now();
        let mut headers = req.headers.clone();
        if let Some(p) = &req.persona {
            headers.insert("x-t3pt-persona".into(), p.clone());
        }
        let spec = HttpRequestSpec {
            url: req.url.clone(),
            method: req.method.to_uppercase(),
            headers,
            body: req.body.clone().filter(|b| !b.is_empty()),
            timeout_ms: Some(60_000),
        };
        let resp = self
            .host
            .http_request(&spec)
            .await
            .map_err(|e| BrokerError::Transport(e.to_string()))?;
        if resp.status >= 400 {
            return Err(BrokerError::Backend(format!("upstream HTTP {}", resp.status)));
        }
        Ok(BrokeredResponse {
            status: resp.status,
            headers: resp.headers,
            body: resp.body,
            duration_ms: start.elapsed().as_millis() as u64,
        })
    }

    async fn health(&self) -> Result<(), BrokerError> {
        Ok(())
    }
}

pub struct PluginInbox<H: HostServices> {
    host: Arc<H>,
    answers: Arc<tokio::sync::Mutex<std::collections::HashMap<String, String>>>,
}

impl<H: HostServices> PluginInbox<H> {
    pub fn new(host: Arc<H>) -> Self {
        Self {
            host,
            answers: Default::default(),
        }
    }

    pub async fn deliver_answer(&self, id: &InboxId, answer: &str) {
        self.answers.lock().await.insert(id.to_string(), answer.to_string());
    }
}

#[async_trait]
impl<H: HostServices> OperatorInbox for PluginInbox<H> {
    async fn ask(&self, q: InboxQuestion) -> Result<InboxId, InboxError> {
        let id = q.id;
        let n = Notification {
            level: if q.blocking { "action-required".into() } else { "info".into() },
            title: format!("Power-testing question {}", id),
            body: format!(
                "{}{}",
                q.question,
                if q.options.is_empty() {
                    String::new()
                } else {
                    format!(" Options: {}", q.options.join(" | "))
                }
            ),
            link: None,
            correlation_id: Some(id.to_string()),
        };
        let message_ref =
            serde_json::to_string(&n).map_err(|e| InboxError::Backend(e.to_string()))?;
        self.host
            .notify("operator", &message_ref)
            .await
            .map_err(|e| InboxError::Backend(e.to_string()))?;
        Ok(id)
    }

    async fn wait_answer(&self, id: InboxId, timeout: Duration) -> Result<Option<String>, InboxError> {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            if let Some(a) = self.answers.lock().await.get(&id.to_string()).cloned() {
                return Ok(Some(a));
            }
            if std::time::Instant::now() > deadline {
                return Err(InboxError::Timeout);
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }

    async fn open(&self) -> Result<Vec<InboxQuestion>, InboxError> {
        Ok(vec![])
    }
}

pub struct PluginScheduler<H: HostServices> {
    host: Arc<H>,
    tasks: Arc<tokio::sync::Mutex<std::collections::HashMap<String, ScheduledTask>>>,
}

impl<H: HostServices> PluginScheduler<H> {
    pub fn new(host: Arc<H>) -> Self {
        Self {
            host,
            tasks: Default::default(),
        }
    }

    pub async fn take(&self, id: &str) -> Option<ScheduledTask> {
        self.tasks.lock().await.get(id).cloned()
    }

    fn callback_for(task: &ScheduledTask) -> String {
        format!(
            "{}:{}",
            task.kind,
            serde_json::to_string(&task.payload).unwrap_or_default()
        )
    }
}

#[async_trait]
impl<H: HostServices> Scheduler for PluginScheduler<H> {
    async fn schedule_once(
        &self,
        at: chrono::DateTime<chrono::Utc>,
        task: ScheduledTask,
    ) -> Result<String, ScheduleError> {
        let id = format!("once-{}", uuid::Uuid::now_v7());
        self.tasks.lock().await.insert(id.clone(), task.clone());
        let job = ScheduledJob {
            id: id.clone(),
            interval_secs: 0,
            fire_at: at.timestamp().max(0) as u64,
            callback: Self::callback_for(&task),
            enabled: true,
        };
        self.host
            .schedule_add(&job)
            .await
            .map_err(|e| ScheduleError::Backend(e.to_string()))?;
        Ok(id)
    }

    async fn schedule_interval(&self, every: Duration, task: ScheduledTask) -> Result<String, ScheduleError> {
        let id = format!("int-{}", uuid::Uuid::now_v7());
        self.tasks.lock().await.insert(id.clone(), task.clone());
        let job = ScheduledJob {
            id: id.clone(),
            interval_secs: every.as_secs().max(1),
            fire_at: (chrono::Utc::now().timestamp().max(0) + every.as_secs() as i64).max(0) as u64,
            callback: Self::callback_for(&task),
            enabled: true,
        };
        self.host
            .schedule_add(&job)
            .await
            .map_err(|e| ScheduleError::Backend(e.to_string()))?;
        Ok(id)
    }

    async fn cancel(&self, id: &str) -> Result<(), ScheduleError> {
        self.tasks.lock().await.remove(id);
        let job = ScheduledJob {
            id: id.to_string(),
            interval_secs: 0,
            fire_at: 0,
            callback: String::new(),
            enabled: false,
        };
        self.host
            .schedule_add(&job)
            .await
            .map_err(|e| ScheduleError::Backend(e.to_string()))?;
        Ok(())
    }
}

pub struct PluginKnowledgeSink<H: HostServices> {
    host: Arc<H>,
}

impl<H: HostServices> PluginKnowledgeSink<H> {
    pub fn new(host: Arc<H>) -> Self {
        Self { host }
    }
}

#[async_trait]
impl<H: HostServices> KnowledgeSink for PluginKnowledgeSink<H> {
    async fn put(&self, entry: KnowledgeWrite) -> Result<(), SinkError> {
        let key = format!("power-testing/{}", entry.title.to_lowercase().replace(' ', "-"));
        let value = serde_json::to_string(&json!({
            "kind": entry.kind,
            "title": entry.title,
            "body": entry.body,
            "tags": entry.tags,
            "confidence": entry.confidence,
        }))
        .unwrap_or_default();
        self.host
            .memory_set(&key, &value, &[])
            .await
            .map_err(|e| SinkError::Backend(e.to_string()))?;
        let _ = self
            .host
            .audit("knowledge_write", &json!({ "key": key }).to_string())
            .await;
        Ok(())
    }

    async fn search(&self, query: &str, _limit: usize) -> Result<Vec<KnowledgeHit>, SinkError> {
        let _ = query;
        Ok(vec![])
    }
}
