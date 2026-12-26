//! Tracker export connectors (`TrackerConnector`) and the `t3c` MCP bridge.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};

use anyhow::{anyhow, Context, Result};
use async_trait::async_trait;
use chrono::Utc;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackerState {
    Open,
    Done,
    Reopened,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackerLink {
    pub finding_id: String,
    pub tracker: String,
    pub external_id: String,
    pub url: Option<String>,
    pub synced_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrackerFinding {
    pub id: String,
    pub title: String,
    pub severity: String,
    pub description: String,
    pub repro: Vec<String>,
    /// When it was found, in Unix seconds. `t3c` tells people about what is new, not about history.
    pub found_at: i64,
}

#[async_trait]
pub trait TrackerConnector: Send + Sync {
    fn tracker_name(&self) -> &str;
    async fn create(&self, finding: &TrackerFinding) -> Result<TrackerLink>;
    /// `key` names this comment; sending the same key again adds nothing. `at` is when the step
    /// happened, in Unix seconds.
    async fn comment(&self, link: &TrackerLink, key: &str, text: &str, at: i64) -> Result<()>;
    async fn transition(&self, link: &TrackerLink, state: TrackerState) -> Result<()>;
    async fn read_state(&self, link: &TrackerLink) -> Result<TrackerState>;
}

/// Redact secrets/tokens/credentials before any finding leaves the engine.
pub fn redact_text(input: &str) -> String {
    let patterns = [
        (r"(?i)Bearer\s+[A-Za-z0-9._\-]{8,}", "Bearer [REDACTED]"),
        (r"\b(sk|pk|ghp|gho|xoxb|xoxp)-[A-Za-z0-9_\-]{8,}\b", "[REDACTED_TOKEN]"),
        (
            r"(?i)(api_key|token|secret|password|passwd|cookie)\s*[:=]\s*[^\s,;]{4,}",
            "$1=[REDACTED]",
        ),
    ];
    let mut out = input.to_string();
    for (pat, rep) in patterns {
        if let Ok(re) = Regex::new(pat) {
            out = re.replace_all(&out, rep).to_string();
        }
    }
    out
}

pub fn redact_finding(f: &TrackerFinding) -> TrackerFinding {
    TrackerFinding {
        id: f.id.clone(),
        title: redact_text(&f.title),
        severity: f.severity.clone(),
        description: redact_text(&f.description),
        repro: f.repro.iter().map(|r| redact_text(r)).collect(),
        found_at: f.found_at,
    }
}

pub struct T3cTracker {
    platform: String,
    binary: Option<PathBuf>,
}

impl T3cTracker {
    pub fn new(platform: impl Into<String>) -> Self {
        Self {
            platform: platform.into(),
            binary: which::which("t3c").ok(),
        }
    }

    pub fn with_binary(mut self, path: Option<PathBuf>) -> Self {
        self.binary = path;
        self
    }

    pub fn is_installed(&self) -> bool {
        self.binary.as_ref().is_some_and(|p| p.exists())
    }

    async fn call_t3c(&self, tool: &str, args: serde_json::Value) -> Result<serde_json::Value> {
        let bin = self.binary.as_ref().filter(|p| p.exists()).ok_or_else(|| {
            anyhow!(
                "t3c is not installed — Get it in Settings -> Connectors or run `t3pt connectors get t3c`"
            )
        })?;

        let mut child = Command::new(bin)
            .arg("serve")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("spawn {}", bin.display()))?;

        let mut stdin = child.stdin.take().context("t3c stdin")?;
        let mut stdout = BufReader::new(child.stdout.take().context("t3c stdout")?);

        let init = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": { "name": "t3pt", "version": env!("CARGO_PKG_VERSION") }
            }
        });
        stdin.write_all(init.to_string().as_bytes()).await?;
        stdin.write_all(b"\n").await?;
        stdin.flush().await?;
        let mut line = String::new();
        stdout.read_line(&mut line).await?;

        let call = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": tool,
                "arguments": args
            }
        });
        stdin.write_all(call.to_string().as_bytes()).await?;
        stdin.write_all(b"\n").await?;
        stdin.flush().await?;
        line.clear();
        stdout.read_line(&mut line).await?;

        drop(stdin);
        let _ = child.wait().await;

        let resp: serde_json::Value = serde_json::from_str(&line)
            .with_context(|| format!("invalid JSON-RPC response from t3c: {line}"))?;
        if let Some(err) = resp.get("error") {
            anyhow::bail!("t3c error: {err}");
        }
        let result = resp.get("result").cloned().unwrap_or(json!({}));
        // A platform refusal is a successful RPC whose result is flagged isError.
        if result["isError"] == true {
            let reason = result["content"][0]["text"].as_str().unwrap_or("refused");
            anyhow::bail!("t3c refused {tool}: {reason}");
        }
        Ok(result)
    }
}

#[async_trait]
impl TrackerConnector for T3cTracker {
    fn tracker_name(&self) -> &str {
        &self.platform
    }

    async fn create(&self, finding: &TrackerFinding) -> Result<TrackerLink> {
        let safe = redact_finding(finding);
        let res = self
            .call_t3c(
                "tasks.create",
                json!({
                    "platform": self.platform,
                    "key": safe.id,
                    "args": {
                        "title": safe.title,
                        "severity": safe.severity,
                        "body": safe.description,
                        "at": safe.found_at,
                    }
                }),
            )
            .await?;

        let rec = &res["structuredContent"]["record"];
        Ok(TrackerLink {
            finding_id: safe.id,
            tracker: self.platform.clone(),
            external_id: rec["external_id"].as_str().unwrap_or("pending").to_string(),
            url: rec["url"].as_str().map(str::to_string),
            synced_at: Utc::now().timestamp(),
        })
    }

    async fn comment(&self, link: &TrackerLink, key: &str, text: &str, at: i64) -> Result<()> {
        let safe_text = redact_text(text);
        self.call_t3c(
            "tasks.comment",
            json!({
                "platform": self.platform,
                "key": format!("{}:comment:{key}", link.finding_id),
                "args": {
                    "external_id": link.external_id,
                    "text": safe_text,
                    "at": at,
                }
            }),
        )
        .await?;
        Ok(())
    }

    async fn transition(&self, link: &TrackerLink, state: TrackerState) -> Result<()> {
        let state_str = match state {
            TrackerState::Open | TrackerState::Reopened => "reopen",
            TrackerState::Done => "done",
        };
        self.call_t3c(
            "tasks.transition",
            json!({
                "platform": self.platform,
                // t3c answers a repeated key from its record, so closing a second time needs a new one.
                "key": format!("{}:transition:{state_str}:{}", link.finding_id, Utc::now().timestamp()),
                "args": {
                    "external_id": link.external_id,
                    "state": state_str,
                }
            }),
        )
        .await?;
        Ok(())
    }

    async fn read_state(&self, link: &TrackerLink) -> Result<TrackerState> {
        let res = self
            .call_t3c(
                "tasks.get",
                json!({
                    "platform": self.platform,
                    "key": format!("{}:get", link.finding_id),
                    "args": { "external_id": link.external_id }
                }),
            )
            .await?;
        let s = res["structuredContent"]["record"]["state"]
            .as_str()
            .unwrap_or("open")
            .to_ascii_lowercase();
        if s.contains("closed") || s.contains("done") || s.contains("completed") {
            Ok(TrackerState::Done)
        } else {
            Ok(TrackerState::Open)
        }
    }
}

#[derive(Default, Clone)]
pub struct TrackerLinkStore {
    links: Arc<Mutex<HashMap<(String, String), TrackerLink>>>,
}

impl TrackerLinkStore {
    pub fn get(&self, finding_id: &str, tracker: &str) -> Option<TrackerLink> {
        self.links
            .lock()
            .unwrap()
            .get(&(finding_id.to_string(), tracker.to_string()))
            .cloned()
    }

    pub fn put(&self, link: TrackerLink) {
        self.links
            .lock()
            .unwrap()
            .insert((link.finding_id.clone(), link.tracker.clone()), link);
    }

    pub fn len(&self) -> usize {
        self.links.lock().unwrap().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

pub async fn export_finding(
    store: &TrackerLinkStore,
    connector: &dyn TrackerConnector,
    finding: &TrackerFinding,
    seen_again: bool,
    is_fixed: bool,
    team_allows_transition: bool,
) -> Result<TrackerLink> {
    let safe = redact_finding(finding);
    let tracker = connector.tracker_name();

    if let Some(existing) = store.get(&safe.id, tracker) {
        if is_fixed && team_allows_transition {
            connector.transition(&existing, TrackerState::Done).await?;
        } else if seen_again {
            connector
                .comment(
                    &existing,
                    &Utc::now().timestamp().to_string(),
                    &format!("Seen again in latest run: {}", safe.title),
                    Utc::now().timestamp(),
                )
                .await?;
        }
        return Ok(existing);
    }

    let link = connector.create(&safe).await?;
    store.put(link.clone());
    Ok(link)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeTracker {
        creates: Mutex<Vec<TrackerFinding>>,
        comments: Mutex<Vec<String>>,
        transitions: Mutex<Vec<TrackerState>>,
    }

    impl FakeTracker {
        fn new() -> Self {
            Self {
                creates: Mutex::new(Vec::new()),
                comments: Mutex::new(Vec::new()),
                transitions: Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait]
    impl TrackerConnector for FakeTracker {
        fn tracker_name(&self) -> &str {
            "zoho-projects"
        }
        async fn create(&self, finding: &TrackerFinding) -> Result<TrackerLink> {
            self.creates.lock().unwrap().push(finding.clone());
            Ok(TrackerLink {
                finding_id: finding.id.clone(),
                tracker: "zoho-projects".into(),
                external_id: "bug-1".into(),
                url: Some("https://projects.zoho.com/bug-1".into()),
                synced_at: 1000,
            })
        }
        async fn comment(&self, _link: &TrackerLink, _key: &str, text: &str, _at: i64) -> Result<()> {
            self.comments.lock().unwrap().push(text.to_string());
            Ok(())
        }
        async fn transition(&self, _link: &TrackerLink, state: TrackerState) -> Result<()> {
            self.transitions.lock().unwrap().push(state);
            Ok(())
        }
        async fn read_state(&self, _link: &TrackerLink) -> Result<TrackerState> {
            Ok(TrackerState::Open)
        }
    }

    fn sample_finding() -> TrackerFinding {
        TrackerFinding {
            id: "finding-1".into(),
            title: "SQLi in /login".into(),
            severity: "high".into(),
            description: "Param user is injectable".into(),
            repro: vec!["curl http://localhost/login".into()],
            found_at: 1000,
        }
    }

    #[tokio::test]
    async fn export_twice_makes_one_link() {
        let store = TrackerLinkStore::default();
        let fake = FakeTracker::new();
        let f = sample_finding();

        let l1 = export_finding(&store, &fake, &f, false, false, false)
            .await
            .unwrap();
        let l2 = export_finding(&store, &fake, &f, false, false, false)
            .await
            .unwrap();
        assert_eq!(l1.external_id, l2.external_id);
        assert_eq!(store.len(), 1);
        assert_eq!(fake.creates.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn seen_again_comments_instead_of_creating() {
        let store = TrackerLinkStore::default();
        let fake = FakeTracker::new();
        let f = sample_finding();

        export_finding(&store, &fake, &f, false, false, false)
            .await
            .unwrap();
        export_finding(&store, &fake, &f, true, false, false)
            .await
            .unwrap();
        assert_eq!(fake.creates.lock().unwrap().len(), 1);
        assert_eq!(fake.comments.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn fixed_finding_transitions_when_the_team_allows() {
        let store = TrackerLinkStore::default();
        let fake = FakeTracker::new();
        let f = sample_finding();

        export_finding(&store, &fake, &f, false, false, false)
            .await
            .unwrap();
        export_finding(&store, &fake, &f, false, true, false)
            .await
            .unwrap();
        assert!(fake.transitions.lock().unwrap().is_empty());

        export_finding(&store, &fake, &f, false, true, true)
            .await
            .unwrap();
        assert_eq!(fake.transitions.lock().unwrap().as_slice(), &[TrackerState::Done]);
    }

    #[tokio::test]
    async fn t3c_not_installed_reports_get_it_and_the_engine_still_runs() {
        let tracker = T3cTracker::new("zoho-projects").with_binary(None);
        assert!(!tracker.is_installed());
        let err = tracker.create(&sample_finding()).await.unwrap_err();
        assert!(err.to_string().contains("Get it"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_write_t3c_refuses_is_an_error_not_an_export() {
        use std::os::unix::fs::PermissionsExt;
        // What `t3c serve` answers when the platform rejects a write: a result flagged isError.
        let script = std::env::temp_dir().join(format!("t3c-refuses-{}", std::process::id()));
        std::fs::write(
            &script,
            concat!(
                "#!/bin/sh\n",
                "read a; echo '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{}}'\n",
                "read b; echo '{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"isError\":true,",
                "\"content\":[{\"type\":\"text\",\"text\":\"Input Parameter Missing: name\"}]}}'\n",
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();

        let tracker = T3cTracker::new("zoho-projects").with_binary(Some(script.clone()));
        let out = tracker.create(&sample_finding()).await;
        std::fs::remove_file(&script).ok();

        let err = out.expect_err("a refused write must not be recorded as exported");
        assert!(err.to_string().contains("Input Parameter Missing"), "{err}");
    }

    #[tokio::test]
    async fn redaction_runs_before_anything_leaves() {
        let store = TrackerLinkStore::default();
        let fake = FakeTracker::new();
        let f = TrackerFinding {
            id: "finding-sec".into(),
            title: "Leaked Bearer abcdefgh12345678".into(),
            severity: "critical".into(),
            description: "Found api_key=SUPERSECRET999 and sk-live-1234567890".into(),
            repro: vec![],
            found_at: 1000,
        };
        export_finding(&store, &fake, &f, false, false, false)
            .await
            .unwrap();
        let sent = &fake.creates.lock().unwrap()[0];
        assert!(!sent.title.contains("abcdefgh12345678"));
        assert!(!sent.description.contains("SUPERSECRET999"));
        assert!(!sent.description.contains("1234567890"));
    }
}
