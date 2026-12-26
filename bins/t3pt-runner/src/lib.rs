//! Self-hosted pull runner library: Ed25519 request signing, transient zeroized
//! job tokens, archive/repo safety validation, container isolation spec,
//! 90s heartbeat / idempotent claim loop, and X25519 sealed result upload.

use anyhow::{bail, Context, Result};
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use t3rnel_power_testing_core::{
    ed25519_sign, ed25519_verify, seal_box, sha512_hex, SealedBox,
};
use zeroize::Zeroizing;

pub const HEADER_RUNNER_ID: &str = "x-runner-id";
pub const HEADER_RUNNER_TS: &str = "x-runner-timestamp";
pub const HEADER_RUNNER_NONCE: &str = "x-runner-nonce";
pub const HEADER_RUNNER_SIG: &str = "x-runner-signature";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunnerCapability {
    Scan,
    Browser,
    Emulator,
    Device,
    Maintenance,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IsolationPhase {
    /// Initial workspace fetch phase where authenticated repository clone is allowed.
    CloneOnly,
    /// Execution phase with unprivileged user, read-only rootfs, no capabilities, no egress.
    Isolated,
}

/// Container / sandbox isolation policy enforced before running untrusted target workspaces.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IsolationPolicy {
    pub unprivileged_uid: u32,
    pub read_only_rootfs: bool,
    pub drop_all_caps: bool,
    pub memory_limit_mb: u64,
    pub pids_limit: u32,
    pub cpu_quota_pct: u32,
    pub network_phase: IsolationPhase,
}

impl Default for IsolationPolicy {
    fn default() -> Self {
        Self {
            unprivileged_uid: 65_534,
            read_only_rootfs: true,
            drop_all_caps: true,
            memory_limit_mb: 2048,
            pids_limit: 256,
            cpu_quota_pct: 200,
            network_phase: IsolationPhase::Isolated,
        }
    }
}

impl IsolationPolicy {
    pub fn validate(&self) -> Result<()> {
        if self.unprivileged_uid == 0 {
            bail!("isolation policy refuses root UID 0");
        }
        if !self.read_only_rootfs {
            bail!("isolation policy requires read_only_rootfs = true");
        }
        if !self.drop_all_caps {
            bail!("isolation policy requires drop_all_caps = true");
        }
        if self.memory_limit_mb == 0 || self.pids_limit == 0 {
            bail!("isolation policy requires bounded memory and pid limits");
        }
        Ok(())
    }

    pub fn execution_network_mode(&self) -> &'static str {
        match self.network_phase {
            IsolationPhase::CloneOnly => "egress-git-only",
            IsolationPhase::Isolated => "none",
        }
    }
}

/// Limits protecting runner workers from zip bombs, path traversal, symlinks, and git hooks.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct ArchiveLimits {
    pub max_file_bytes: u64,
    pub max_total_bytes: u64,
    pub max_files: usize,
}

impl Default for ArchiveLimits {
    fn default() -> Self {
        Self {
            max_file_bytes: 32 * 1024 * 1024,
            max_total_bytes: 512 * 1024 * 1024,
            max_files: 50_000,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ArchiveEntryMeta {
    pub rel_path: String,
    pub uncompressed_bytes: u64,
    pub is_symlink: bool,
}

pub fn validate_archive_entries(entries: &[ArchiveEntryMeta], limits: &ArchiveLimits) -> Result<()> {
    if entries.len() > limits.max_files {
        bail!(
            "archive rejected: file count {} exceeds max {}",
            entries.len(),
            limits.max_files
        );
    }
    let mut total: u64 = 0;
    for entry in entries {
        if entry.is_symlink {
            bail!("archive rejected: symlink not allowed ({})", entry.rel_path);
        }
        if entry.uncompressed_bytes > limits.max_file_bytes {
            bail!(
                "archive rejected: file {} exceeds max size ({} bytes)",
                entry.rel_path,
                entry.uncompressed_bytes
            );
        }
        total = total
            .checked_add(entry.uncompressed_bytes)
            .context("archive size overflow")?;
        if total > limits.max_total_bytes {
            bail!(
                "archive rejected: total uncompressed size exceeds {} bytes",
                limits.max_total_bytes
            );
        }
        validate_safe_repo_path(&entry.rel_path)?;
    }
    Ok(())
}

pub fn validate_safe_repo_path(rel_path: &str) -> Result<()> {
    let normalized = rel_path.replace('\\', "/");
    if normalized.starts_with('/') || normalized.is_empty() {
        bail!("unsafe archive/repo path '{}'", rel_path);
    }
    for comp in Path::new(&normalized).components() {
        match comp {
            std::path::Component::ParentDir
            | std::path::Component::RootDir
            | std::path::Component::Prefix(_) => {
                bail!("path traversal forbidden in archive/repo entry '{}'", rel_path);
            }
            _ => {}
        }
    }
    let lower = normalized.to_ascii_lowercase();
    if lower.contains(".git/hooks/") || lower.ends_with(".git/hooks") || lower == ".git/config" {
        bail!("forbidden git hook or config override in archive entry '{}'", rel_path);
    }
    Ok(())
}

/// Zeroized transient per-job credential that never touches disk and never prints in Debug.
pub struct TransientJobToken(Zeroizing<String>);

impl TransientJobToken {
    pub fn new(token: String) -> Self {
        Self(Zeroizing::new(token))
    }

    pub fn expose(&self) -> &str {
        self.0.as_str()
    }
}

impl std::fmt::Debug for TransientJobToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TransientJobToken([REDACTED])")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunnerRegistration {
    pub runner_id: String,
    pub public_key_b64: String,
    pub capabilities: Vec<RunnerCapability>,
    pub max_concurrency: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClaimRequest {
    pub runner_id: String,
    pub capabilities: Vec<RunnerCapability>,
    pub active_jobs: usize,
    pub max_concurrency: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClaimedJob {
    pub job_id: String,
    pub run_id: String,
    pub idempotency_key: String,
    pub job_token: String,
    pub lease_expires_at: DateTime<Utc>,
    pub coordinator_x25519_public_b64: String,
    pub payload: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobHeartbeat {
    pub runner_id: String,
    pub timestamp: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SealedJobResult {
    pub runner_id: String,
    pub job_id: String,
    pub idempotency_key: String,
    pub ok: bool,
    pub sealed_payload: SealedBox,
}

/// Signs a runner HTTP request payload bound to method, path, timestamp, nonce, and SHA-512 body digest.
pub fn canonical_runner_sig_input(
    runner_id: &str,
    method: &str,
    path: &str,
    timestamp: i64,
    nonce: &str,
    body: &[u8],
) -> String {
    let body_hash = sha512_hex(body);
    format!(
        "t3pt-runner-v1|{}|{}|{}|{}|{}|{}",
        runner_id,
        method.to_ascii_uppercase(),
        path,
        timestamp,
        nonce,
        body_hash
    )
}

pub fn sign_runner_request(
    runner_id: &str,
    signing_key: &[u8; 32],
    method: &str,
    path: &str,
    timestamp: i64,
    nonce: &str,
    body: &[u8],
) -> String {
    let input = canonical_runner_sig_input(runner_id, method, path, timestamp, nonce, body);
    let sig = ed25519_sign(signing_key, input.as_bytes());
    B64.encode(sig)
}

/// The signed parts of one runner request, as received.
pub struct SignedRunnerRequest<'a> {
    pub runner_id: &'a str,
    pub method: &'a str,
    pub path: &'a str,
    pub timestamp: i64,
    pub nonce: &'a str,
    pub body: &'a [u8],
    pub signature_b64: &'a str,
}

pub fn verify_runner_request(req: &SignedRunnerRequest<'_>, verifying_key: &[u8; 32], now_ts: i64) -> bool {
    let SignedRunnerRequest { runner_id, method, path, timestamp, nonce, body, signature_b64 } = *req;
    if (now_ts - timestamp).abs() > 60 {
        return false;
    }
    let Ok(sig_vec) = B64.decode(signature_b64.trim()) else {
        return false;
    };
    if sig_vec.len() != 64 {
        return false;
    }
    let mut sig_arr = [0u8; 64];
    sig_arr.copy_from_slice(&sig_vec);
    let input = canonical_runner_sig_input(runner_id, method, path, timestamp, nonce, body);
    ed25519_verify(verifying_key, input.as_bytes(), &sig_arr)
}

#[derive(Clone)]
pub struct CoordinatorClient {
    pub coordinator_url: String,
    pub runner_id: String,
    signing_key: Arc<Zeroizing<[u8; 32]>>,
    pub verifying_key: [u8; 32],
    pub capabilities: Vec<RunnerCapability>,
    pub max_concurrency: usize,
    http: reqwest::Client,
}

impl CoordinatorClient {
    pub fn new(
        coordinator_url: impl Into<String>,
        runner_id: impl Into<String>,
        signing_key: [u8; 32],
        verifying_key: [u8; 32],
        capabilities: Vec<RunnerCapability>,
        max_concurrency: usize,
    ) -> Result<Self> {
        let url = coordinator_url.into().trim_end_matches('/').to_string();
        if !(url.starts_with("https://")
            || url.starts_with("http://127.0.0.1")
            || url.starts_with("http://localhost"))
        {
            bail!("coordinator URL must use https:// (or loopback for local dev): {url}");
        }
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(Self {
            coordinator_url: url,
            runner_id: runner_id.into(),
            signing_key: Arc::new(Zeroizing::new(signing_key)),
            verifying_key,
            capabilities,
            max_concurrency: max_concurrency.max(1),
            http,
        })
    }

    async fn post_signed<Req: Serialize, Resp: for<'de> Deserialize<'de>>(
        &self,
        path: &str,
        body: &Req,
        job_token: Option<&TransientJobToken>,
    ) -> Result<Resp> {
        let bytes = serde_json::to_vec(body)?;
        let ts = Utc::now().timestamp();
        let nonce = uuid::Uuid::now_v7().to_string();
        let sig = sign_runner_request(
            &self.runner_id,
            &self.signing_key,
            "POST",
            path,
            ts,
            &nonce,
            &bytes,
        );
        let url = format!("{}{}", self.coordinator_url, path);
        let mut req = self
            .http
            .post(&url)
            .header("content-type", "application/json")
            .header(HEADER_RUNNER_ID, &self.runner_id)
            .header(HEADER_RUNNER_TS, ts.to_string())
            .header(HEADER_RUNNER_NONCE, &nonce)
            .header(HEADER_RUNNER_SIG, &sig)
            .body(bytes);
        if let Some(tok) = job_token {
            req = req.bearer_auth(tok.expose());
        }
        let resp = req.send().await?;
        let status = resp.status();
        if !status.is_success() {
            let err_body = resp.text().await.unwrap_or_default();
            bail!("coordinator {} returned HTTP {}: {}", path, status, err_body);
        }
        Ok(resp.json::<Resp>().await?)
    }

    pub async fn register(&self) -> Result<()> {
        let reg = RunnerRegistration {
            runner_id: self.runner_id.clone(),
            public_key_b64: B64.encode(self.verifying_key),
            capabilities: self.capabilities.clone(),
            max_concurrency: self.max_concurrency,
        };
        let _: serde_json::Value = self.post_signed("/v1/runner/register", &reg, None).await?;
        Ok(())
    }

    pub async fn claim(&self, active_jobs: usize) -> Result<Option<ClaimedJob>> {
        if active_jobs >= self.max_concurrency {
            return Ok(None);
        }
        let req = ClaimRequest {
            runner_id: self.runner_id.clone(),
            capabilities: self.capabilities.clone(),
            active_jobs,
            max_concurrency: self.max_concurrency,
        };
        self.post_signed("/v1/runner/claim", &req, None).await
    }

    pub async fn heartbeat(&self, job_id: &str, token: &TransientJobToken) -> Result<()> {
        let path = format!("/v1/runner/jobs/{}/heartbeat", job_id);
        let hb = JobHeartbeat {
            runner_id: self.runner_id.clone(),
            timestamp: Utc::now(),
        };
        let _: serde_json::Value = self.post_signed(&path, &hb, Some(token)).await?;
        Ok(())
    }

    pub async fn submit_sealed_result(
        &self,
        job: &ClaimedJob,
        token: &TransientJobToken,
        ok: bool,
        result_value: &serde_json::Value,
    ) -> Result<serde_json::Value> {
        let pk_bytes = B64
            .decode(&job.coordinator_x25519_public_b64)
            .context("decode coordinator X25519 public key")?;
        if pk_bytes.len() != 32 {
            bail!("invalid coordinator X25519 public key length");
        }
        let mut pk_arr = [0u8; 32];
        pk_arr.copy_from_slice(&pk_bytes);
        let aad = format!("runner:{}/job:{}", self.runner_id, job.job_id);
        let plain = serde_json::to_vec(result_value)?;
        let sealed_payload = seal_box(&pk_arr, aad.as_bytes(), &plain)?;
        let path = format!("/v1/runner/jobs/{}/result", job.job_id);
        let submission = SealedJobResult {
            runner_id: self.runner_id.clone(),
            job_id: job.job_id.clone(),
            idempotency_key: job.idempotency_key.clone(),
            ok,
            sealed_payload,
        };
        self.post_signed(&path, &submission, Some(token)).await
    }
}

/// Runs one claim -> validate isolation -> periodic heartbeat -> sealed result cycle.
pub async fn run_once<F, Fut>(
    client: &CoordinatorClient,
    policy: &IsolationPolicy,
    heartbeat_interval: Duration,
    executor: F,
) -> Result<bool>
where
    F: FnOnce(ClaimedJob) -> Fut,
    Fut: std::future::Future<Output = Result<(bool, serde_json::Value)>>,
{
    policy.validate()?;
    let Some(job) = client.claim(0).await? else {
        return Ok(false);
    };
    let token = TransientJobToken::new(job.job_token.clone());
    let job_id = job.job_id.clone();

    let (stop_tx, mut stop_rx) = tokio::sync::watch::channel(false);
    let hb_client = client.clone();
    let hb_token = TransientJobToken::new(token.expose().to_string());
    let hb_job_id = job_id.clone();
    let hb_task = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = tokio::time::sleep(heartbeat_interval) => {
                    let _ = hb_client.heartbeat(&hb_job_id, &hb_token).await;
                }
                _ = stop_rx.changed() => {
                    if *stop_rx.borrow() {
                        break;
                    }
                }
            }
        }
    });

    let (ok, output) = executor(job.clone()).await?;
    let _ = stop_tx.send(true);
    let _ = hb_task.await;
    client
        .submit_sealed_result(&job, &token, ok, &output)
        .await?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::Bytes,
        extract::{Path as AxumPath, State},
        http::{HeaderMap, StatusCode},
        routing::post,
        Json, Router,
    };
    use std::collections::{HashMap, HashSet};
    use std::sync::{Arc, Mutex};
    use t3rnel_power_testing_core::{
        generate_ed25519_keypair, generate_x25519_keypair, open_box,
    };

    #[derive(Clone)]
    struct SimCoordinator {
        coord_x25519_pk_b64: String,
        runners: Arc<Mutex<HashMap<String, [u8; 32]>>>,
        jobs: Arc<Mutex<Vec<SimJob>>>,
        completed_ids: Arc<Mutex<HashSet<String>>>,
        completion_count: Arc<Mutex<usize>>,
        heartbeats: Arc<Mutex<usize>>,
    }

    #[derive(Clone)]
    struct SimJob {
        job_id: String,
        run_id: String,
        idempotency_key: String,
        claimed_by: Option<String>,
        token: Option<String>,
        lease_expires_at: DateTime<Utc>,
        completed: bool,
        sealed: Option<SealedBox>,
    }

    fn verify_headers(
        st: &SimCoordinator,
        headers: &HeaderMap,
        method: &str,
        path: &str,
        body: &[u8],
    ) -> std::result::Result<String, (StatusCode, String)> {
        let rid = headers
            .get(HEADER_RUNNER_ID)
            .and_then(|v| v.to_str().ok())
            .ok_or((StatusCode::UNAUTHORIZED, "missing runner id".into()))?
            .to_string();
        let ts: i64 = headers
            .get(HEADER_RUNNER_TS)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse().ok())
            .ok_or((StatusCode::UNAUTHORIZED, "missing timestamp".into()))?;
        let nonce = headers
            .get(HEADER_RUNNER_NONCE)
            .and_then(|v| v.to_str().ok())
            .ok_or((StatusCode::UNAUTHORIZED, "missing nonce".into()))?;
        let sig = headers
            .get(HEADER_RUNNER_SIG)
            .and_then(|v| v.to_str().ok())
            .ok_or((StatusCode::UNAUTHORIZED, "missing signature".into()))?;
        let vk = st
            .runners
            .lock()
            .unwrap()
            .get(&rid)
            .copied()
            .ok_or((StatusCode::FORBIDDEN, "unknown runner".into()))?;
        let signed = SignedRunnerRequest {
            runner_id: &rid,
            method,
            path,
            timestamp: ts,
            nonce,
            body,
            signature_b64: sig,
        };
        if !verify_runner_request(&signed, &vk, Utc::now().timestamp()) {
            return Err((StatusCode::FORBIDDEN, "invalid Ed25519 signature".into()));
        }
        Ok(rid)
    }

    async fn sim_register(
        State(st): State<SimCoordinator>,
        Json(reg): Json<RunnerRegistration>,
    ) -> std::result::Result<Json<serde_json::Value>, (StatusCode, String)> {
        let raw = B64
            .decode(&reg.public_key_b64)
            .map_err(|_| (StatusCode::BAD_REQUEST, "bad key".into()))?;
        if raw.len() != 32 {
            return Err((StatusCode::BAD_REQUEST, "bad key len".into()));
        }
        let mut vk = [0u8; 32];
        vk.copy_from_slice(&raw);
        st.runners.lock().unwrap().insert(reg.runner_id, vk);
        Ok(Json(serde_json::json!({ "ok": true })))
    }

    async fn sim_claim(
        State(st): State<SimCoordinator>,
        headers: HeaderMap,
        body: Bytes,
    ) -> std::result::Result<Json<Option<ClaimedJob>>, (StatusCode, String)> {
        let rid = verify_headers(&st, &headers, "POST", "/v1/runner/claim", &body)?;
        let req: ClaimRequest = serde_json::from_slice(&body)
            .map_err(|_| (StatusCode::BAD_REQUEST, "bad json".into()))?;
        if req.active_jobs >= req.max_concurrency {
            return Ok(Json(None));
        }
        let mut jobs = st.jobs.lock().unwrap();
        let now = Utc::now();
        for j in jobs.iter_mut() {
            let lease_free = j.claimed_by.is_none() || j.lease_expires_at <= now;
            if !j.completed && lease_free {
                let tok = format!("tok-{}-{}", j.job_id, uuid::Uuid::now_v7());
                j.claimed_by = Some(rid);
                j.token = Some(tok.clone());
                j.lease_expires_at = now + chrono::Duration::seconds(90);
                return Ok(Json(Some(ClaimedJob {
                    job_id: j.job_id.clone(),
                    run_id: j.run_id.clone(),
                    idempotency_key: j.idempotency_key.clone(),
                    job_token: tok,
                    lease_expires_at: j.lease_expires_at,
                    coordinator_x25519_public_b64: st.coord_x25519_pk_b64.clone(),
                    payload: serde_json::json!({ "target": "https://staging.example.com" }),
                })));
            }
        }
        Ok(Json(None))
    }

    async fn sim_heartbeat(
        State(st): State<SimCoordinator>,
        AxumPath(job_id): AxumPath<String>,
        headers: HeaderMap,
        body: Bytes,
    ) -> std::result::Result<Json<serde_json::Value>, (StatusCode, String)> {
        let path = format!("/v1/runner/jobs/{job_id}/heartbeat");
        let rid = verify_headers(&st, &headers, "POST", &path, &body)?;
        let auth = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.strip_prefix("Bearer "))
            .ok_or((StatusCode::UNAUTHORIZED, "missing job token".into()))?;
        let mut jobs = st.jobs.lock().unwrap();
        let j = jobs
            .iter_mut()
            .find(|x| x.job_id == job_id)
            .ok_or((StatusCode::NOT_FOUND, "job missing".into()))?;
        if j.claimed_by.as_deref() != Some(rid.as_str()) || j.token.as_deref() != Some(auth) {
            return Err((StatusCode::FORBIDDEN, "stolen or mismatched lease".into()));
        }
        j.lease_expires_at = Utc::now() + chrono::Duration::seconds(90);
        *st.heartbeats.lock().unwrap() += 1;
        Ok(Json(serde_json::json!({ "ok": true })))
    }

    async fn sim_result(
        State(st): State<SimCoordinator>,
        AxumPath(job_id): AxumPath<String>,
        headers: HeaderMap,
        body: Bytes,
    ) -> std::result::Result<Json<serde_json::Value>, (StatusCode, String)> {
        let path = format!("/v1/runner/jobs/{job_id}/result");
        let rid = verify_headers(&st, &headers, "POST", &path, &body)?;
        let auth = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.strip_prefix("Bearer "))
            .ok_or((StatusCode::UNAUTHORIZED, "missing job token".into()))?;
        let res: SealedJobResult = serde_json::from_slice(&body)
            .map_err(|_| (StatusCode::BAD_REQUEST, "bad json".into()))?;
        let mut jobs = st.jobs.lock().unwrap();
        let j = jobs
            .iter_mut()
            .find(|x| x.job_id == job_id)
            .ok_or((StatusCode::NOT_FOUND, "job missing".into()))?;
        if j.claimed_by.as_deref() != Some(rid.as_str()) || j.token.as_deref() != Some(auth) {
            return Err((StatusCode::FORBIDDEN, "stolen or expired lease".into()));
        }
        let mut done_set = st.completed_ids.lock().unwrap();
        if done_set.insert(res.idempotency_key.clone()) {
            *st.completion_count.lock().unwrap() += 1;
            j.completed = true;
            j.sealed = Some(res.sealed_payload);
        }
        Ok(Json(serde_json::json!({ "recorded": true })))
    }

    #[test]
    fn hostile_archive_and_isolation_policy_are_strictly_enforced() {
        assert!(IsolationPolicy::default().validate().is_ok());
        assert_eq!(IsolationPolicy::default().execution_network_mode(), "none");
        assert!(IsolationPolicy {
            unprivileged_uid: 0,
            ..IsolationPolicy::default()
        }
        .validate()
        .is_err());

        let limits = ArchiveLimits::default();
        assert!(validate_archive_entries(
            &[ArchiveEntryMeta {
                rel_path: "src/lib.rs".into(),
                uncompressed_bytes: 1024,
                is_symlink: false,
            }],
            &limits
        )
        .is_ok());

        for bad in [
            ArchiveEntryMeta {
                rel_path: "../../etc/passwd".into(),
                uncompressed_bytes: 64,
                is_symlink: false,
            },
            ArchiveEntryMeta {
                rel_path: "link.txt".into(),
                uncompressed_bytes: 64,
                is_symlink: true,
            },
            ArchiveEntryMeta {
                rel_path: ".git/hooks/post-checkout".into(),
                uncompressed_bytes: 64,
                is_symlink: false,
            },
            ArchiveEntryMeta {
                rel_path: "bomb.bin".into(),
                uncompressed_bytes: 100 * 1024 * 1024,
                is_symlink: false,
            },
        ] {
            assert!(validate_archive_entries(&[bad], &limits).is_err());
        }
    }

    #[tokio::test]
    async fn simulated_coordinator_verifies_lease_failover_auth_capacity_and_sealed_results() {
        let (coord_sk, coord_pk) = generate_x25519_keypair();
        let st = SimCoordinator {
            coord_x25519_pk_b64: B64.encode(coord_pk),
            runners: Default::default(),
            jobs: Arc::new(Mutex::new(vec![
                SimJob {
                    job_id: "job-1".into(),
                    run_id: "run-1".into(),
                    idempotency_key: "idem-1".into(),
                    claimed_by: None,
                    token: None,
                    lease_expires_at: Utc::now() - chrono::Duration::seconds(1),
                    completed: false,
                    sealed: None,
                },
                SimJob {
                    job_id: "job-2".into(),
                    run_id: "run-1".into(),
                    idempotency_key: "idem-2".into(),
                    claimed_by: None,
                    token: None,
                    lease_expires_at: Utc::now() - chrono::Duration::seconds(1),
                    completed: false,
                    sealed: None,
                },
            ])),
            completed_ids: Default::default(),
            completion_count: Arc::new(Mutex::new(0)),
            heartbeats: Arc::new(Mutex::new(0)),
        };

        let app = Router::new()
            .route("/v1/runner/register", post(sim_register))
            .route("/v1/runner/claim", post(sim_claim))
            .route("/v1/runner/jobs/{id}/heartbeat", post(sim_heartbeat))
            .route("/v1/runner/jobs/{id}/result", post(sim_result))
            .with_state(st.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let base = format!("http://{addr}");
        let (r1_sk, r1_vk) = generate_ed25519_keypair();
        let (r2_sk, r2_vk) = generate_ed25519_keypair();

        let r1 = CoordinatorClient::new(
            &base,
            "runner-1",
            *r1_sk,
            r1_vk,
            vec![RunnerCapability::Scan, RunnerCapability::Browser],
            1,
        )
        .unwrap();
        let r2 = CoordinatorClient::new(
            &base,
            "runner-2",
            *r2_sk,
            r2_vk,
            vec![RunnerCapability::Scan],
            1,
        )
        .unwrap();
        r1.register().await.unwrap();
        r2.register().await.unwrap();

        // Capacity gate: active_jobs == max_concurrency skips claiming job-2.
        assert!(r1.claim(1).await.unwrap().is_none());

        // Runner 1 claims job-1, gets killed before completion, lease expires.
        let claimed = r1.claim(0).await.unwrap().expect("runner-1 claimed job-1");
        let stolen_token = TransientJobToken::new(claimed.job_token.clone());
        // Stolen token submitted by runner-2 (wrong Ed25519 key / wrong lease owner) must be rejected.
        assert!(r2
            .submit_sealed_result(&claimed, &stolen_token, true, &serde_json::json!({"ok": true}))
            .await
            .is_err());

        // Force lease expiry as if runner-1 crashed.
        st.jobs.lock().unwrap()[0].lease_expires_at = Utc::now() - chrono::Duration::seconds(5);

        // Runner 2 claims expired job-1 via run_once, sends heartbeat, and seals result.
        let ran = run_once(
            &r2,
            &IsolationPolicy::default(),
            Duration::from_millis(20),
            |job| async move {
                tokio::time::sleep(Duration::from_millis(55)).await;
                Ok((
                    true,
                    serde_json::json!({ "job_id": job.job_id, "findings": 0 }),
                ))
            },
        )
        .await
        .unwrap();
        assert!(ran);
        assert!(*st.heartbeats.lock().unwrap() >= 1);
        assert_eq!(*st.completion_count.lock().unwrap(), 1);

        // Coordinator opens sealed box result with its private X25519 key.
        let sealed = st.jobs.lock().unwrap()[0].sealed.clone().unwrap();
        let plain = open_box(&coord_sk, b"runner:runner-2/job:job-1", &sealed).unwrap();
        let decoded: serde_json::Value = serde_json::from_slice(&plain).unwrap();
        assert_eq!(decoded["job_id"], "job-1");

        // Duplicate result submission does not double-complete.
        let tok2 = TransientJobToken::new(st.jobs.lock().unwrap()[0].token.clone().unwrap());
        let dup_job = ClaimedJob {
            job_id: "job-1".into(),
            run_id: "run-1".into(),
            idempotency_key: "idem-1".into(),
            job_token: tok2.expose().to_string(),
            lease_expires_at: Utc::now() + chrono::Duration::seconds(30),
            coordinator_x25519_public_b64: B64.encode(coord_pk),
            payload: serde_json::json!({}),
        };
        r2.submit_sealed_result(&dup_job, &tok2, true, &serde_json::json!({}))
            .await
            .unwrap();
        assert_eq!(*st.completion_count.lock().unwrap(), 1);

        srv.abort();
    }
}
