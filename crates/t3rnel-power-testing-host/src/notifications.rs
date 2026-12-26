//! Host issue & approval webhook adapters for Slack, Jira, and Linear.

use anyhow::{bail, Result};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use t3rnel_power_testing_core::{Finding, GateVerdict, RunId};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GateNotification {
    pub run_id: RunId,
    pub project_name: String,
    pub verdict: GateVerdict,
    pub summary: String,
    pub open_critical: usize,
    pub open_high: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalNotification {
    pub run_id: RunId,
    pub prompt_id: String,
    pub action: String,
    pub summary: String,
}

#[async_trait]
pub trait HostNotificationSink: Send + Sync {
    async fn notify_gate(&self, msg: &GateNotification) -> Result<()>;
    async fn notify_approval(&self, msg: &ApprovalNotification) -> Result<()>;
    async fn create_finding_issue(&self, finding: &Finding) -> Result<String>;
}

fn validate_webhook_url(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if !(trimmed.starts_with("https://")
        || trimmed.starts_with("http://127.0.0.1")
        || trimmed.starts_with("http://localhost"))
    {
        bail!("notification endpoint must use https:// (or loopback for local dev): {trimmed}");
    }
    Ok(trimmed.to_string())
}

#[derive(Clone)]
pub struct SlackWebhookNotifier {
    pub webhook_url: String,
    http: reqwest::Client,
}

impl SlackWebhookNotifier {
    pub fn new(webhook_url: &str) -> Result<Self> {
        Ok(Self {
            webhook_url: validate_webhook_url(webhook_url)?,
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(10))
                .redirect(reqwest::redirect::Policy::none())
                .build()?,
        })
    }
}

#[async_trait]
impl HostNotificationSink for SlackWebhookNotifier {
    async fn notify_gate(&self, msg: &GateNotification) -> Result<()> {
        let text = format!(
            "[t3pt] {} gate: {:?} ({}) — critical={} high={}",
            msg.project_name, msg.verdict, msg.summary, msg.open_critical, msg.open_high
        );
        let resp = self
            .http
            .post(&self.webhook_url)
            .json(&serde_json::json!({ "text": text }))
            .send()
            .await?;
        if !resp.status().is_success() {
            bail!("slack webhook failed with {}", resp.status());
        }
        Ok(())
    }

    async fn notify_approval(&self, msg: &ApprovalNotification) -> Result<()> {
        let text = format!(
            "[t3pt] Approval needed for run {} ({}): {}",
            msg.run_id, msg.action, msg.summary
        );
        let resp = self
            .http
            .post(&self.webhook_url)
            .json(&serde_json::json!({ "text": text }))
            .send()
            .await?;
        if !resp.status().is_success() {
            bail!("slack webhook failed with {}", resp.status());
        }
        Ok(())
    }

    async fn create_finding_issue(&self, finding: &Finding) -> Result<String> {
        let text = format!(
            "[t3pt] [{}] {}: {}",
            finding.severity.as_str().to_uppercase(),
            finding.title,
            finding.description
        );
        let resp = self
            .http
            .post(&self.webhook_url)
            .json(&serde_json::json!({ "text": text }))
            .send()
            .await?;
        if !resp.status().is_success() {
            bail!("slack webhook failed with {}", resp.status());
        }
        Ok(finding.id.to_string())
    }
}

#[derive(Clone)]
pub struct JiraIssueNotifier {
    pub endpoint_url: String,
    pub project_key: String,
    pub auth_bearer: String,
    http: reqwest::Client,
}

impl JiraIssueNotifier {
    pub fn new(endpoint_url: &str, project_key: &str, auth_bearer: &str) -> Result<Self> {
        Ok(Self {
            endpoint_url: validate_webhook_url(endpoint_url)?,
            project_key: project_key.to_string(),
            auth_bearer: auth_bearer.to_string(),
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(10))
                .redirect(reqwest::redirect::Policy::none())
                .build()?,
        })
    }
}

#[async_trait]
impl HostNotificationSink for JiraIssueNotifier {
    async fn notify_gate(&self, _msg: &GateNotification) -> Result<()> {
        Ok(())
    }

    async fn notify_approval(&self, _msg: &ApprovalNotification) -> Result<()> {
        Ok(())
    }

    async fn create_finding_issue(&self, finding: &Finding) -> Result<String> {
        let body = serde_json::json!({
            "fields": {
                "project": { "key": self.project_key },
                "summary": format!("[{}] {}", finding.severity.as_str(), finding.title),
                "description": finding.description,
                "issuetype": { "name": "Bug" }
            }
        });
        let resp = self
            .http
            .post(&self.endpoint_url)
            .bearer_auth(&self.auth_bearer)
            .json(&body)
            .send()
            .await?;
        if !resp.status().is_success() {
            bail!("jira issue create failed with {}", resp.status());
        }
        let val: serde_json::Value = resp.json().await.unwrap_or_default();
        Ok(val
            .get("key")
            .or_else(|| val.get("id"))
            .and_then(|v| v.as_str())
            .unwrap_or("created")
            .to_string())
    }
}

#[derive(Clone)]
pub struct LinearIssueNotifier {
    pub graphql_url: String,
    pub team_id: String,
    pub api_key: String,
    http: reqwest::Client,
}

impl LinearIssueNotifier {
    pub fn new(graphql_url: &str, team_id: &str, api_key: &str) -> Result<Self> {
        Ok(Self {
            graphql_url: validate_webhook_url(graphql_url)?,
            team_id: team_id.to_string(),
            api_key: api_key.to_string(),
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(10))
                .redirect(reqwest::redirect::Policy::none())
                .build()?,
        })
    }
}

#[async_trait]
impl HostNotificationSink for LinearIssueNotifier {
    async fn notify_gate(&self, _msg: &GateNotification) -> Result<()> {
        Ok(())
    }

    async fn notify_approval(&self, _msg: &ApprovalNotification) -> Result<()> {
        Ok(())
    }

    async fn create_finding_issue(&self, finding: &Finding) -> Result<String> {
        let body = serde_json::json!({
            "query": "mutation IssueCreate($input: IssueCreateInput!) { issueCreate(input: $input) { success issue { identifier } } }",
            "variables": {
                "input": {
                    "teamId": self.team_id,
                    "title": format!("[{}] {}", finding.severity.as_str(), finding.title),
                    "description": finding.description
                }
            }
        });
        let resp = self
            .http
            .post(&self.graphql_url)
            .header("Authorization", &self.api_key)
            .json(&body)
            .send()
            .await?;
        if !resp.status().is_success() {
            bail!("linear issue create failed with {}", resp.status());
        }
        let val: serde_json::Value = resp.json().await.unwrap_or_default();
        Ok(val
            .pointer("/data/issueCreate/issue/identifier")
            .and_then(|v| v.as_str())
            .unwrap_or("LIN-1")
            .to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{routing::post, Json, Router};
    use std::sync::{Arc, Mutex};
    use t3rnel_power_testing_core::{FindingId, FindingStatus, ProjectId, Severity};

    #[tokio::test]
    async fn slack_jira_and_linear_notifiers_deliver_structured_payloads() {
        let received: Arc<Mutex<Vec<serde_json::Value>>> = Default::default();
        let cap = received.clone();
        let app = Router::new()
            .route(
                "/slack",
                post(move |Json(v): Json<serde_json::Value>| {
                    let cap = cap.clone();
                    async move {
                        cap.lock().unwrap().push(v);
                        Json(serde_json::json!({ "ok": true }))
                    }
                }),
            )
            .route(
                "/jira",
                post(|| async { Json(serde_json::json!({ "key": "QA-42" })) }),
            )
            .route(
                "/linear",
                post(|| async {
                    Json(serde_json::json!({
                        "data": { "issueCreate": { "success": true, "issue": { "identifier": "ENG-99" } } }
                    }))
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let slack = SlackWebhookNotifier::new(&format!("http://{addr}/slack")).unwrap();
        slack
            .notify_gate(&GateNotification {
                run_id: RunId::new(),
                project_name: "demo".into(),
                verdict: GateVerdict::Fail,
                summary: "1 critical open".into(),
                open_critical: 1,
                open_high: 0,
            })
            .await
            .unwrap();
        assert_eq!(received.lock().unwrap().len(), 1);

        let finding = Finding {
            id: FindingId::new(),
            project_id: ProjectId::new(),
            run_id: RunId::new(),
            cycle: Some(1),
            title: "DB persistence failure".into(),
            description: "Order lost after page reload".into(),
            severity: Severity::Critical,
            status: FindingStatus::Confirmed,
            source: "journey".into(),
            surface: None,
            state_fingerprint: None,
            repro: vec![],
            evidence: vec![],
            judge: None,
            flake: None,
            module: None,
            claim_ids: vec![],
            owner_hint: None,
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
        };

        let jira = JiraIssueNotifier::new(&format!("http://{addr}/jira"), "QA", "tok").unwrap();
        assert_eq!(jira.create_finding_issue(&finding).await.unwrap(), "QA-42");

        let linear =
            LinearIssueNotifier::new(&format!("http://{addr}/linear"), "team-1", "lin_api")
                .unwrap();
        assert_eq!(linear.create_finding_issue(&finding).await.unwrap(), "ENG-99");

        // Plain HTTP non-loopback endpoints are rejected.
        assert!(SlackWebhookNotifier::new("http://hooks.slack.com/services/1/2/3").is_err());

        srv.abort();
    }
}
