//! Asks the operator, through the inbox, to approve an action.

use async_trait::async_trait;
use std::sync::Arc;
use t3rnel_power_testing_core::*;
use t3rnel_power_testing_gateway::{ApprovalBroker, ApprovalError, ApprovalGrant, ApprovalRequest};
use t3rnel_power_testing_host::ports::{InboxQuestion, OperatorInbox};

pub struct InboxApprovalBroker {
    pub inbox: Arc<dyn OperatorInbox>,
    pub project_id: ProjectId,
}

#[async_trait]
impl ApprovalBroker for InboxApprovalBroker {
    async fn request(&self, req: &ApprovalRequest) -> Result<ApprovalGrant, ApprovalError> {
        let q = InboxQuestion {
            id: InboxId::new(),
            project_id: self.project_id,
            run_id: Some(req.run_id),
            question: format!(
                "Approve {} on '{}' by {}? Reason: {} Params: {}",
                req.tool,
                req.target,
                req.agent.as_str(),
                req.reason,
                req.params_summary
            ),
            options: vec!["approve".into(), "deny".into()],
            blocking: true,
            context_refs: vec![],
            asked_at: chrono::Utc::now(),
        };
        let id = self
            .inbox
            .ask(q)
            .await
            .map_err(|e| ApprovalError::Backend(e.to_string()))?;
        let ans = self
            .inbox
            .wait_answer(id, std::time::Duration::from_secs(120))
            .await
            .map_err(|_| ApprovalError::Timeout)?;
        let granted = ans
            .as_deref()
            .map(|a| a.trim().eq_ignore_ascii_case("approve") || a.trim().eq_ignore_ascii_case("yes"))
            .unwrap_or(false);
        Ok(ApprovalGrant {
            granted,
            grant_id: Some(id.to_string()),
            expires_at: None,
        })
    }
}
