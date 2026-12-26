//! The operator inbox, kept in the engine's database.

use crate::ports::*;
use async_trait::async_trait;
use std::time::Duration;
use t3rnel_power_testing_core::*;
use t3rnel_power_testing_store::{self as store, Store};

/// Store-backed operator inbox.
pub struct DbInbox {
    pub store: Store,
}

#[async_trait]
impl OperatorInbox for DbInbox {
    async fn ask(&self, q: InboxQuestion) -> Result<InboxId, InboxError> {
        let row = store::inbox::insert(
            &self.store,
            &store::inbox::NewInboxItem {
                project_id: q.project_id,
                run_id: q.run_id,
                kind: "question".into(),
                question: q.question,
                options: q.options,
                blocking: q.blocking,
                context_refs: q.context_refs,
            },
        )
        .await
        .map_err(|e| InboxError::Backend(e.to_string()))?;
        Ok(row.id)
    }

    async fn wait_answer(&self, id: InboxId, timeout: Duration) -> Result<Option<String>, InboxError> {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            if let Some(row) = store::inbox::get(&self.store, id)
                .await
                .map_err(|e| InboxError::Backend(e.to_string()))?
            {
                if row.status == "answered" {
                    return Ok(row.answer);
                }
            }
            if std::time::Instant::now() > deadline {
                return Err(InboxError::Timeout);
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }

    async fn open(&self) -> Result<Vec<InboxQuestion>, InboxError> {
        let rows = store::inbox::list(&self.store, None, Some("open"))
            .await
            .map_err(|e| InboxError::Backend(e.to_string()))?;
        Ok(rows
            .into_iter()
            .map(|r| InboxQuestion {
                id: r.id,
                project_id: r.project_id,
                run_id: r.run_id,
                question: r.question,
                options: serde_json::from_value(r.options).unwrap_or_default(),
                blocking: r.blocking,
                context_refs: serde_json::from_value(r.context_refs).unwrap_or_default(),
                asked_at: r.created_at,
            })
            .collect())
    }
}
