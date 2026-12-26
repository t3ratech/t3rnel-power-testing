//! Plugin SDK: `HostServices` trait and `InProcessHost` runtime.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use tokio::sync::Mutex;

pub mod wire {
    use serde::{Deserialize, Serialize};
    use std::collections::BTreeMap;

    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct HttpRequestSpec {
        pub url: String,
        pub method: String,
        #[serde(default)]
        pub headers: BTreeMap<String, String>,
        #[serde(default)]
        pub body: Option<Vec<u8>>,
        #[serde(default)]
        pub timeout_ms: Option<u64>,
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct HttpResponse {
        pub status: u16,
        #[serde(default)]
        pub headers: BTreeMap<String, String>,
        #[serde(default)]
        pub body: Vec<u8>,
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct Notification {
        pub level: String,
        pub title: String,
        pub body: String,
        #[serde(default)]
        pub link: Option<String>,
        #[serde(default)]
        pub correlation_id: Option<String>,
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct ScheduledJob {
        pub id: String,
        pub interval_secs: u64,
        pub fire_at: u64,
        pub callback: String,
        pub enabled: bool,
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct PluginIdentity {
        pub id: String,
        pub version: String,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "lowercase")]
    pub enum StatusLevel {
        Ok,
        Warn,
        Error,
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct BriefingReport {
        pub plugin: PluginIdentity,
        pub level: StatusLevel,
        pub headline: String,
        #[serde(default)]
        pub items: Vec<String>,
        #[serde(default)]
        pub actions: Vec<String>,
        #[serde(default)]
        pub metrics: BTreeMap<String, String>,
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct StatusReport {
        pub plugin: PluginIdentity,
        pub level: StatusLevel,
        pub headline: String,
        #[serde(default)]
        pub metrics: BTreeMap<String, String>,
        #[serde(default)]
        pub detail: String,
    }
}

#[derive(Debug, thiserror::Error)]
pub enum HostSdkError {
    #[error("denied: {0}")]
    Denied(String),
    #[error("transport: {0}")]
    Transport(String),
    #[error("io: {0}")]
    Io(String),
}

#[async_trait]
pub trait HostServices: Send + Sync + 'static {
    async fn http_request(&self, spec: &wire::HttpRequestSpec) -> Result<wire::HttpResponse, HostSdkError>;
    async fn notify(&self, channel: &str, message_json: &str) -> Result<(), HostSdkError>;
    async fn schedule_add(&self, job: &wire::ScheduledJob) -> Result<(), HostSdkError>;
    async fn schedule_due(&self, now_unix: u64) -> Result<Vec<wire::ScheduledJob>, HostSdkError>;
    async fn memory_set(&self, key: &str, value: &str, labels: &[String]) -> Result<(), HostSdkError>;
    async fn memory_get(&self, key: &str) -> Result<Option<String>, HostSdkError>;
    async fn audit(&self, event: &str, detail_json: &str) -> Result<(), HostSdkError>;
}

/// File-backed `HostServices` implementation enforcing host allowlists, memory KV,
/// job schedules, and structured audit logs for local and single-node operation.
pub struct InProcessHost {
    state_dir: PathBuf,
    allowed_hosts: Vec<String>,
    client: reqwest::Client,
    jobs: Mutex<HashMap<String, wire::ScheduledJob>>,
    memory: Mutex<HashMap<String, String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct AuditRecord {
    ts: chrono::DateTime<chrono::Utc>,
    event: String,
    detail: String,
}

impl InProcessHost {
    pub fn open(state_dir: impl AsRef<Path>) -> anyhow::Result<Self> {
        let dir = state_dir.as_ref().to_path_buf();
        std::fs::create_dir_all(&dir)?;

        let allowed_hosts = std::env::var("T3PT_PLUGIN_ALLOWED_HOSTS")
            .unwrap_or_else(|_| "localhost,127.0.0.1".into())
            .split(',')
            .map(|s| s.trim().trim_end_matches('.').to_ascii_lowercase())
            .filter(|s| !s.is_empty() && s != "*" && s != "*.*")
            .collect();

        let mem_path = dir.join("memory.json");
        let memory_map: HashMap<String, String> = if mem_path.exists() {
            std::fs::read_to_string(&mem_path)
                .ok()
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_default()
        } else {
            HashMap::new()
        };

        let jobs_path = dir.join("jobs.json");
        let jobs_map: HashMap<String, wire::ScheduledJob> = if jobs_path.exists() {
            std::fs::read_to_string(&jobs_path)
                .ok()
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_default()
        } else {
            HashMap::new()
        };

        Ok(Self {
            state_dir: dir,
            allowed_hosts,
            client: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
            jobs: Mutex::new(jobs_map),
            memory: Mutex::new(memory_map),
        })
    }

    fn host_allowed(&self, raw_url: &str) -> Result<String, HostSdkError> {
        let parsed = url::Url::parse(raw_url)
            .map_err(|e| HostSdkError::Denied(format!("invalid URL: {}", e)))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(HostSdkError::Denied("unsupported URL scheme".into()));
        }
        if !parsed.username().is_empty() || parsed.password().is_some() {
            return Err(HostSdkError::Denied("URL userinfo is rejected".into()));
        }
        let host = parsed
            .host_str()
            .ok_or_else(|| HostSdkError::Denied("URL missing host".into()))?
            .trim_end_matches('.')
            .to_ascii_lowercase();
        let allowed = self.allowed_hosts.iter().any(|pat| {
            if pat == "*" || pat == &host {
                return pat != "*";
            }
            if let Some(suffix) = pat.strip_prefix("*.") {
                return !suffix.is_empty() && (host == suffix || host.ends_with(&format!(".{}", suffix)));
            }
            false
        });
        if allowed {
            Ok(host)
        } else {
            Err(HostSdkError::Denied(format!(
                "egress host '{}' is not in plugin allowlist",
                host
            )))
        }
    }
}

#[async_trait]
impl HostServices for InProcessHost {
    async fn http_request(&self, spec: &wire::HttpRequestSpec) -> Result<wire::HttpResponse, HostSdkError> {
        let host = self.host_allowed(&spec.url)?;
        let env = if matches!(host.as_str(), "localhost" | "127.0.0.1" | "::1") {
            t3rnel_power_testing_core::EnvironmentTag::Local
        } else {
            t3rnel_power_testing_core::EnvironmentTag::Staging
        };
        t3rnel_power_testing_gateway::validate_resolved_target(&spec.url, env, true)
            .await
            .map_err(HostSdkError::Denied)?;
        let method: reqwest::Method = spec
            .method
            .parse()
            .map_err(|_| HostSdkError::Denied("invalid HTTP method".into()))?;
        let mut req = self.client.request(method, &spec.url);
        for (k, v) in &spec.headers {
            req = req.header(k, v);
        }
        if let Some(body) = &spec.body {
            if !body.is_empty() {
                req = req.body(body.clone());
            }
        }
        if let Some(ms) = spec.timeout_ms {
            req = req.timeout(std::time::Duration::from_millis(ms));
        }
        let resp = req
            .send()
            .await
            .map_err(|e| HostSdkError::Transport(e.to_string()))?;
        let status = resp.status().as_u16();
        let headers: BTreeMap<String, String> = resp
            .headers()
            .iter()
            .filter_map(|(k, v)| v.to_str().ok().map(|s| (k.to_string(), s.to_string())))
            .collect();
        let body = resp
            .bytes()
            .await
            .map_err(|e| HostSdkError::Transport(e.to_string()))?
            .to_vec();
        Ok(wire::HttpResponse { status, headers, body })
    }

    async fn notify(&self, channel: &str, message_json: &str) -> Result<(), HostSdkError> {
        self.audit(&format!("notify:{}", channel), message_json).await
    }

    async fn schedule_add(&self, job: &wire::ScheduledJob) -> Result<(), HostSdkError> {
        let mut guard = self.jobs.lock().await;
        guard.insert(job.id.clone(), job.clone());
        let data = serde_json::to_string_pretty(&*guard)
            .map_err(|e| HostSdkError::Io(e.to_string()))?;
        std::fs::write(self.state_dir.join("jobs.json"), data)
            .map_err(|e| HostSdkError::Io(e.to_string()))?;
        Ok(())
    }

    async fn schedule_due(&self, now_unix: u64) -> Result<Vec<wire::ScheduledJob>, HostSdkError> {
        let mut guard = self.jobs.lock().await;
        let mut due = Vec::new();
        for job in guard.values_mut() {
            if job.enabled && job.fire_at <= now_unix {
                due.push(job.clone());
                if job.interval_secs > 0 {
                    job.fire_at = now_unix + job.interval_secs;
                } else {
                    job.enabled = false;
                }
            }
        }
        Ok(due)
    }

    async fn memory_set(&self, key: &str, value: &str, _labels: &[String]) -> Result<(), HostSdkError> {
        let mut guard = self.memory.lock().await;
        guard.insert(key.to_string(), value.to_string());
        let data = serde_json::to_string_pretty(&*guard)
            .map_err(|e| HostSdkError::Io(e.to_string()))?;
        std::fs::write(self.state_dir.join("memory.json"), data)
            .map_err(|e| HostSdkError::Io(e.to_string()))?;
        Ok(())
    }

    async fn memory_get(&self, key: &str) -> Result<Option<String>, HostSdkError> {
        Ok(self.memory.lock().await.get(key).cloned())
    }

    async fn audit(&self, event: &str, detail_json: &str) -> Result<(), HostSdkError> {
        use std::io::Write;
        let rec = AuditRecord {
            ts: chrono::Utc::now(),
            event: event.to_string(),
            detail: detail_json.to_string(),
        };
        let line = serde_json::to_string(&rec).map_err(|e| HostSdkError::Io(e.to_string()))?;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.state_dir.join("audit.jsonl"))
            .map_err(|e| HostSdkError::Io(e.to_string()))?;
        writeln!(file, "{}", line).map_err(|e| HostSdkError::Io(e.to_string()))?;
        Ok(())
    }
}

pub mod supervised {
    use super::InProcessHost;
    use axum::Router;
    use std::sync::Arc;

    pub struct SupervisedHandle {
        pub host: Arc<InProcessHost>,
        listen_addr: String,
    }

    impl SupervisedHandle {
        pub async fn serve(self, router: Router) -> anyhow::Result<()> {
            if let Ok(sock) = std::env::var("T3PT_PLUGIN_SOCKET") {
                if !sock.trim().is_empty() {
                    let _ = std::fs::remove_file(&sock);
                    let listener = tokio::net::UnixListener::bind(&sock)?;
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        let _ = std::fs::set_permissions(&sock, std::fs::Permissions::from_mode(0o600));
                    }
                    tracing::info!("supervised plugin serving on unix socket {}", sock);
                    axum::serve(listener, router).await?;
                    return Ok(());
                }
            }
            let local_only = std::env::var("T3PT_LOCAL_ONLY")
                .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
                .unwrap_or(false);
            let has_token = std::env::var("T3PT_API_TOKEN")
                .map(|v| !v.trim().is_empty())
                .unwrap_or(false);
            if !(has_token
                || (local_only && t3rnel_power_testing_core::is_loopback_bind(&self.listen_addr)))
            {
                anyhow::bail!(
                    "supervised TCP fallback requires T3PT_PLUGIN_SOCKET, T3PT_API_TOKEN, or T3PT_LOCAL_ONLY=1 on loopback"
                );
            }
            let listener = tokio::net::TcpListener::bind(&self.listen_addr).await?;
            tracing::info!("supervised plugin serving on {}", self.listen_addr);
            axum::serve(listener, router).await?;
            Ok(())
        }
    }

    /// Attach to a supervisor environment when `T3RNEL_SUPERVISED=1` or `T3PT_PLUGIN_SOCKET` is present.
    pub async fn attach(plugin_id: &str) -> anyhow::Result<Option<SupervisedHandle>> {
        let supervised = std::env::var("T3RNEL_SUPERVISED")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false)
            || std::env::var("T3PT_PLUGIN_SOCKET")
                .map(|v| !v.trim().is_empty())
                .unwrap_or(false);
        if !supervised {
            return Ok(None);
        }
        let state_dir = std::env::var("T3PT_PLUGIN_HOME")
            .unwrap_or_else(|_| format!("t3pt-plugin-{}", plugin_id.replace('.', "-")));
        let host = Arc::new(InProcessHost::open(&state_dir)?);
        let listen_addr =
            std::env::var("T3PT_PLUGIN_LISTEN").unwrap_or_else(|_| "127.0.0.1:4787".into());
        Ok(Some(SupervisedHandle { host, listen_addr }))
    }
}
