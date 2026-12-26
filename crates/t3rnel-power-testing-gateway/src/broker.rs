//! Tool Gateway pipeline: policy, DNS-aware SSRF check, secret scanning, rate limits,
//! approvals, host-bound secret injection, and output redaction.

use crate::policy::{
    normalize_target_host, scan_for_secrets, validate_resolved_target, ActionRequest,
    CompiledPolicy, Decision,
};
use crate::secrets::{SecretBroker, SecretHandle};
use regex::Regex;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use t3rnel_power_testing_core::*;
use tokio::sync::Mutex;

#[async_trait::async_trait]
pub trait ApprovalBroker: Send + Sync {
    async fn request(&self, req: &ApprovalRequest) -> Result<ApprovalGrant, ApprovalError>;
}

#[derive(Debug, Clone)]
pub struct ApprovalRequest {
    pub agent: AgentRole,
    pub run_id: RunId,
    pub tool: String,
    pub target: String,
    pub reason: String,
    pub params_summary: String,
}

#[derive(Debug, Clone)]
pub struct ApprovalGrant {
    pub granted: bool,
    pub grant_id: Option<String>,
    pub expires_at: Option<chrono::DateTime<chrono::Utc>>,
}

#[derive(Debug, thiserror::Error)]
pub enum ApprovalError {
    #[error("approval denied: {0}")]
    Denied(String),
    #[error("approval timeout")]
    Timeout,
    #[error("backend: {0}")]
    Backend(String),
}

pub struct Gateway {
    policy: CompiledPolicy,
    secrets: Arc<dyn SecretBroker>,
    approvals: Option<Arc<dyn ApprovalBroker>>,
    master_key: Option<VaultMasterKey>,
    /// Signed scope attestations minted from verified ownership proofs. A hostile request
    /// that carries none gets the one covering its target, so verifying a domain once is
    /// what authorises adversarial testing of it.
    attestations: Vec<SignedAttestation>,
    rate: Mutex<HashMap<String, Vec<Instant>>>,
    run_counts: Mutex<HashMap<RunId, u64>>,
}

impl Gateway {
    pub fn new(policy: CompiledPolicy, secrets: Arc<dyn SecretBroker>) -> Self {
        Self {
            policy,
            secrets,
            approvals: None,
            master_key: None,
            attestations: Vec::new(),
            rate: Mutex::new(HashMap::new()),
            run_counts: Mutex::new(HashMap::new()),
        }
    }

    pub fn with_approvals(mut self, a: Arc<dyn ApprovalBroker>) -> Self {
        self.approvals = Some(a);
        self
    }

    pub fn with_master_key(mut self, master_key: VaultMasterKey) -> Self {
        self.master_key = Some(master_key);
        self
    }

    pub fn with_attestations(mut self, attestations: Vec<SignedAttestation>) -> Self {
        self.attestations = attestations;
        self
    }

    /// The signed attestation covering `target`, if one verifies under the master key.
    fn attestation_for(&self, target: &str) -> Option<SignedAttestation> {
        let mk = self.master_key.as_ref()?;
        self.attestations
            .iter()
            .find(|a| a.verify(target, mk.as_bytes()).unwrap_or(false))
            .cloned()
    }

    pub async fn check(&self, req: &ActionRequest) -> Decision {
        let leaks = scan_for_secrets(&req.params);
        if !leaks.is_empty() {
            return Decision::deny(format!(
                "params contain secret-like material: {}",
                leaks.join(", ")
            ));
        }
        if !self.check_rate(req).await {
            return Decision::deny("rate limit exceeded");
        }
        let attached;
        let req = if req.class == ActionClass::Hostile && req.attestation.is_none() {
            match self.attestation_for(&req.target) {
                Some(att) => {
                    let mut r = req.clone();
                    r.attestation = Some(att);
                    attached = r;
                    &attached
                }
                None => req,
            }
        } else {
            req
        };
        let d = self
            .policy
            .evaluate_with_key(req, self.master_key.as_ref());
        if !d.allow && !d.needs_approval {
            return d;
        }
        if let Err(reason) = validate_resolved_target(
            &req.target,
            req.env,
            self.policy.raw.block_private_ips_on_non_local,
        )
        .await
        {
            return Decision::deny(reason);
        }
        d
    }

    async fn check_rate(&self, req: &ActionRequest) -> bool {
        let role_key = format!("role:{}", req.agent.as_str());
        let per_min = self
            .policy
            .raw
            .role_rate_per_min
            .get(req.agent.as_str())
            .copied()
            .unwrap_or(600);
        if !self.hit(&role_key, per_min, Duration::from_secs(60)).await {
            return false;
        }
        let max = self.policy.raw.run_max_requests;
        if max > 0 {
            let mut counts = self.run_counts.lock().await;
            let c = counts.entry(req.run_id).or_insert(0);
            if *c >= max {
                return false;
            }
            *c += 1;
        }
        true
    }

    async fn hit(&self, key: &str, max: u32, window: Duration) -> bool {
        let mut rate = self.rate.lock().await;
        let now = Instant::now();
        let entries = rate.entry(key.to_string()).or_default();
        entries.retain(|t| now.duration_since(*t) < window);
        if entries.len() >= max as usize {
            return false;
        }
        entries.push(now);
        true
    }

    pub async fn authorize(&self, req: &ActionRequest) -> Result<Decision, GatewayError> {
        let decision = self.check(req).await;
        if !decision.allow && decision.needs_approval {
            if let Some(approvals) = &self.approvals {
                let grant = approvals
                    .request(&ApprovalRequest {
                        agent: req.agent,
                        run_id: req.run_id,
                        tool: req.tool.clone(),
                        target: req.target.clone(),
                        reason: decision.reason.clone().unwrap_or_default(),
                        params_summary: truncate(&req.params.to_string(), 200),
                    })
                    .await
                    .map_err(|e| GatewayError::Approval(e.to_string()))?;
                if grant.granted {
                    return Ok(Decision::allow());
                }
                return Ok(Decision::deny("approval denied by operator"));
            }
        }
        Ok(decision)
    }

    /// Resolves host-bound vault secrets (`$secret:<name>` and `{{vault:<persona>/<field>}}`).
    pub async fn inject_secrets(
        &self,
        params: &Value,
        refs: &[String],
    ) -> Result<Value, GatewayError> {
        self.inject_secrets_for_target(params, refs, None).await
    }

    pub async fn inject_secrets_for_target(
        &self,
        params: &Value,
        refs: &[String],
        target: Option<&str>,
    ) -> Result<Value, GatewayError> {
        let host_owned = target.and_then(normalize_target_host);
        let target_host = host_owned.as_deref();
        let mut out = params.clone();

        for name in refs {
            let handle = SecretHandle::new(name);
            let value = self
                .secrets
                .resolve_for_host(&handle, target_host)
                .await
                .map_err(|e| GatewayError::Secret(e.to_string()))?;
            substitute_secret(&mut out, name, &value);
        }

        let placeholders = collect_vault_placeholders(&out);
        for (raw_tag, entry, field) in placeholders {
            let handle = SecretHandle::new(&entry);
            let resolved = self
                .secrets
                .resolve_for_host(&handle, target_host)
                .await
                .map_err(|e| GatewayError::Secret(e.to_string()))?;
            let replacement = extract_vault_field(resolved.as_str(), field.as_deref())?;
            replace_string_literal(&mut out, &raw_tag, &replacement);
        }

        Ok(out)
    }

    pub async fn redact(&self, value: &Value, refs: &[String]) -> Value {
        let mut s = serde_json::to_string(value).unwrap_or_default();
        for name in refs {
            if let Ok(v) = self.secrets.resolve(&SecretHandle::new(name)).await {
                if !v.is_empty() {
                    s = s.replace(v.as_str(), "[REDACTED]");
                }
                if let Ok(parsed) = serde_json::from_str::<Value>(v.as_str()) {
                    redact_json_strings(&parsed, &mut s);
                }
            }
        }
        s = redact_pattern_leaks(&s);
        serde_json::from_str(&s).unwrap_or_else(|_| Value::String("[REDACTED]".into()))
    }

    pub fn policy(&self) -> &CompiledPolicy {
        &self.policy
    }

    pub fn secrets(&self) -> &Arc<dyn SecretBroker> {
        &self.secrets
    }
}

fn redact_json_strings(secret_val: &Value, target_json_str: &mut String) {
    match secret_val {
        Value::String(s) if s.len() >= 4 => {
            *target_json_str = target_json_str.replace(s.as_str(), "[REDACTED]");
        }
        Value::Array(arr) => {
            for item in arr {
                redact_json_strings(item, target_json_str);
            }
        }
        Value::Object(obj) => {
            for (k, v) in obj {
                if !matches!(k.as_str(), "host" | "allowed_hosts" | "username" | "email") {
                    redact_json_strings(v, target_json_str);
                }
            }
        }
        _ => {}
    }
}

fn redact_pattern_leaks(input: &str) -> String {
    static REDACT_RES: OnceLock<Vec<Regex>> = OnceLock::new();
    let res = REDACT_RES.get_or_init(|| {
        [
            r"(?i)bearer\s+[A-Za-z0-9_\-\.]{20,}",
            r"(?i)(sk|rk)-(proj-|live-|test-)?[A-Za-z0-9_\-]{18,}",
            r"(?i)(sk_live|rk_live|pk_live)_[A-Za-z0-9]{16,}",
            r"AIza[0-9A-Za-z\-_]{35}",
            r"(ghp_[A-Za-z0-9]{24,}|github_pat_[A-Za-z0-9_]{30,})",
            r"AKIA[0-9A-Z]{16}",
            r"eyJ[A-Za-z0-9_\-]{20,}\.[A-Za-z0-9_\-]{20,}(\.[A-Za-z0-9_\-]+)?",
            r"-----BEGIN [A-Z ]*PRIVATE KEY-----",
        ]
        .iter()
        .map(|p| Regex::new(p).unwrap())
        .collect()
    });
    let mut out = input.to_string();
    for re in res {
        out = re.replace_all(&out, "[REDACTED]").into_owned();
    }
    out
}

fn collect_vault_placeholders(v: &Value) -> Vec<(String, String, Option<String>)> {
    static VAULT_TAG_RE: OnceLock<Regex> = OnceLock::new();
    let re = VAULT_TAG_RE
        .get_or_init(|| Regex::new(r"\{\{vault:([A-Za-z0-9_.-]+)(?:/([A-Za-z0-9_.-]+))?\}\}").unwrap());
    let mut out = Vec::new();
    let text = serde_json::to_string(v).unwrap_or_default();
    for cap in re.captures_iter(&text) {
        let full = cap.get(0).map(|m| m.as_str()).unwrap_or("").to_string();
        let entry = cap.get(1).map(|m| m.as_str()).unwrap_or("").to_string();
        let field = cap.get(2).map(|m| m.as_str().to_string());
        if !entry.is_empty() && !out.iter().any(|(t, _, _)| t == &full) {
            out.push((full, entry, field));
        }
    }
    out
}

fn extract_vault_field(raw: &str, field: Option<&str>) -> Result<String, GatewayError> {
    let Some(f) = field else {
        return Ok(raw.to_string());
    };
    let parsed: Value = serde_json::from_str(raw)
        .map_err(|_| GatewayError::Secret(format!("vault entry is not JSON for field '{f}'")))?;
    parsed
        .get(f)
        .and_then(|v| v.as_str())
        .map(String::from)
        .ok_or_else(|| GatewayError::Secret(format!("missing field '{f}' in vault entry")))
}

fn replace_string_literal(v: &mut Value, pat: &str, replacement: &str) {
    match v {
        Value::String(s) if s.contains(pat) => {
            *s = s.replace(pat, replacement);
        }
        Value::Array(a) => {
            for item in a {
                replace_string_literal(item, pat, replacement);
            }
        }
        Value::Object(o) => {
            for (_, item) in o {
                replace_string_literal(item, pat, replacement);
            }
        }
        _ => {}
    }
}

fn substitute_secret(v: &mut Value, name: &str, value: &str) {
    let marker = format!("$secret:{}", name);
    replace_string_literal(v, &marker, value);
}

fn truncate(s: &str, n: usize) -> String {
    let count = s.chars().count();
    if count <= n {
        s.to_string()
    } else {
        let prefix: String = s.chars().take(n).collect();
        format!("{}…", prefix)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum GatewayError {
    #[error("secret: {0}")]
    Secret(String),
    #[error("approval: {0}")]
    Approval(String),
    #[error("denied: {0}")]
    Denied(String),
    #[error("driver: {0}")]
    Driver(String),
}
