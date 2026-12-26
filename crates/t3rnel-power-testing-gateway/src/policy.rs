//! Policy engine for normalized URL scope matching, DNS-aware SSRF defense,
//! explicit role tool allowlists, action-class gating, and signed attestations.

use crate::secrets::SecretHandle;
use regex::Regex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha512};
use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::OnceLock;
use t3rnel_power_testing_core::*;
use url::Url;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionRequest {
    pub agent: AgentRole,
    pub agent_instance: Option<AgentId>,
    pub run_id: RunId,
    pub context_id: Option<ContextId>,
    pub surface: Option<SurfaceId>,
    pub env: EnvironmentTag,
    pub class: ActionClass,
    pub tool: String,
    pub target: String,
    #[serde(default)]
    pub params: serde_json::Value,
    #[serde(default)]
    pub secret_refs: Vec<String>,
    #[serde(default)]
    pub attestation: Option<SignedAttestation>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Decision {
    pub allow: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default)]
    pub needs_approval: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub throttle_key: Option<String>,
}

impl Decision {
    pub fn allow() -> Self {
        Self {
            allow: true,
            reason: None,
            needs_approval: false,
            throttle_key: None,
        }
    }
    pub fn deny(reason: impl Into<String>) -> Self {
        Self {
            allow: false,
            reason: Some(reason.into()),
            needs_approval: false,
            throttle_key: None,
        }
    }
    pub fn approval(reason: impl Into<String>) -> Self {
        Self {
            allow: false,
            reason: Some(reason.into()),
            needs_approval: true,
            throttle_key: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct GatewayPolicy {
    #[serde(default)]
    pub scope_allow: Vec<String>,
    #[serde(default)]
    pub scope_deny: Vec<String>,
    #[serde(default)]
    pub role_tools: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub role_rate_per_min: BTreeMap<String, u32>,
    #[serde(default)]
    pub run_max_requests: u64,
    #[serde(default)]
    pub production_allow: Vec<String>,
    #[serde(default)]
    pub approval_required: Vec<String>,
    #[serde(default)]
    pub block_private_ips_on_non_local: bool,
}

const BROWSER_TOOLS: &[&str] = &[
    "nav",
    "snapshot",
    "click",
    "fill",
    "type",
    "select",
    "press",
    "scroll",
    "wait_for",
    "screenshot",
    "evaluate",
    "vault_login",
    "observe",
    "fetch_url",
    "note",
    "finish",
];

fn with_browser_tools(extra: &[&str]) -> Vec<String> {
    BROWSER_TOOLS.iter().chain(extra).map(|t| t.to_string()).collect()
}

fn default_tools_for_role(role: AgentRole) -> Vec<String> {
    let list: &[&str] = match role {
        AgentRole::Conductor | AgentRole::Reporter => &[
            "get_run_summary",
            "get_findings",
            "get_claims",
            "emit_report",
            "ask_operator",
            "note",
            "finish",
        ],
        AgentRole::Archivist => &[
            "fetch_url",
            "search_docs",
            "emit_claims",
            "ask_operator",
            "note",
            "finish",
        ],
        // An actor also verifies listed scenarios, so it records verdicts and defects.
        AgentRole::Actor => {
            return with_browser_tools(&["get_claims", "emit_finding", "emit_claim_verdict"]);
        }
        // Explorers and fuzzers report what they find as candidates (the judge must
        // reproduce each one) and may run scanners, which stay gated by their own
        // action class and the scope attestation.
        AgentRole::Cartographer => {
            return with_browser_tools(&["run_scanner", "emit_finding", "emit_claims"]);
        }
        AgentRole::InputFuzzer => return with_browser_tools(&["run_scanner", "emit_finding"]),
        AgentRole::Composer => &[
            "get_claims",
            "get_surface_model",
            "get_personas",
            "emit_journey",
            "emit_claim_verdict",
            "note",
            "finish",
        ],
        AgentRole::Witness => &[
            "get_trace",
            "get_observation",
            "emit_claim_verdict",
            "note",
            "finish",
        ],
        AgentRole::ProtocolInspector => &[
            "fetch_url",
            "run_scanner",
            "get_observation",
            "emit_finding",
            "emit_claim_verdict",
            "note",
            "finish",
        ],
        AgentRole::RedTeam => {
            return with_browser_tools(&["run_scanner", "get_observation", "emit_finding"]);
        }
        AgentRole::Judge => &[
            "get_finding",
            "replay_finding",
            "get_observation",
            "emit_verdict",
            "emit_claim_verdict",
            "note",
            "finish",
        ],
        AgentRole::Scribe | AgentRole::Saboteur | AgentRole::Mender => &[
            "get_trace",
            "get_journey",
            "emit_test_file",
            "note",
            "finish",
        ],
        AgentRole::Lorekeeper => &["get_run_summary", "get_trace", "note", "finish"],
        // Inspectors whose toolbelt in the design includes a browser drive the page too.
        AgentRole::PresentationInspector
        | AgentRole::AccessibilityInspector
        | AgentRole::ContentLocaleInspector
        | AgentRole::DiscoverabilityInspector
        | AgentRole::LegalConsentInspector
        | AgentRole::ResilienceInspector => {
            return with_browser_tools(&[
                "get_observation",
                "get_artefact",
                "emit_finding",
                "emit_claim_verdict",
            ]);
        }
        AgentRole::UxInspector => &[
            "get_observation",
            "get_artefact",
            "emit_finding",
            "emit_claim_verdict",
            "note",
            "finish",
        ],
    };
    list.iter().map(|s| (*s).to_string()).collect()
}

impl GatewayPolicy {
    /// Builds a fail-closed baseline policy using concrete per-role tool allowlists.
    /// External targets must explicitly match `scope_allow`.
    pub fn baseline(scope_allow: Vec<String>, scope_deny: Vec<String>) -> Self {
        let mut role_tools = BTreeMap::new();
        let mut role_rate_per_min = BTreeMap::new();
        for role in AgentRole::all() {
            role_tools.insert(role.as_str().to_string(), default_tools_for_role(*role));
            let rpm = match role {
                AgentRole::RedTeam => 90,
                AgentRole::InputFuzzer => 180,
                AgentRole::Actor | AgentRole::Cartographer => 240,
                _ => 600,
            };
            role_rate_per_min.insert(role.as_str().to_string(), rpm);
        }
        Self {
            scope_allow,
            scope_deny,
            role_tools,
            role_rate_per_min,
            run_max_requests: 5000,
            production_allow: vec![],
            approval_required: vec!["destructive:*".into()],
            block_private_ips_on_non_local: true,
        }
    }
}

#[derive(Debug, Clone)]
struct ScopeRule {
    scheme: Option<String>,
    host: String,
    wildcard_subdomain: bool,
    port: Option<u16>,
    path_prefix: String,
    exact_path: bool,
}

impl ScopeRule {
    fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed == "*" || trimmed == "http://*" || trimmed == "https://*" {
            return None;
        }

        if let Some(without_scheme) = trimmed
            .strip_prefix("http://*.")
            .or_else(|| trimmed.strip_prefix("https://*."))
        {
            let scheme = if trimmed.starts_with("https://") {
                "https"
            } else {
                "http"
            };
            let normalized = format!("{scheme}://{without_scheme}");
            let mut rule = Self::parse(&normalized)?;
            rule.wildcard_subdomain = true;
            return Some(rule);
        }

        let has_scheme = trimmed.starts_with("http://") || trimmed.starts_with("https://");
        let candidate = if has_scheme {
            trimmed.to_string()
        } else {
            format!("https://{trimmed}")
        };
        let Ok(parsed) = Url::parse(&candidate) else {
            return None;
        };
        if !parsed.username().is_empty() || parsed.password().is_some() {
            return None;
        }
        let host = normalize_host_str(parsed.host_str()?)?;
        if host.is_empty() || host.contains('*') {
            return None;
        }

        let raw_path = parsed.path();
        let (path_prefix, exact_path) = if let Some(prefix) = raw_path.strip_suffix("/*") {
            (prefix.trim_end_matches('/').to_string(), false)
        } else if raw_path == "*" || raw_path == "/*" {
            (String::new(), false)
        } else {
            (raw_path.trim_end_matches('/').to_string(), !raw_path.is_empty() && raw_path != "/")
        };

        Some(Self {
            scheme: if has_scheme {
                Some(parsed.scheme().to_string())
            } else {
                None
            },
            host,
            wildcard_subdomain: false,
            port: parsed.port_or_known_default().filter(|_| has_scheme),
            path_prefix,
            exact_path,
        })
    }

    fn matches_url(&self, target: &Url) -> bool {
        if !matches!(target.scheme(), "http" | "https") {
            return false;
        }
        if !target.username().is_empty() || target.password().is_some() {
            return false;
        }
        if let Some(expected_scheme) = &self.scheme {
            if target.scheme() != expected_scheme {
                return false;
            }
        }
        if let Some(expected_port) = self.port {
            if target.port_or_known_default() != Some(expected_port) {
                return false;
            }
        }
        let Some(target_host) = target.host_str().and_then(normalize_host_str) else {
            return false;
        };
        let host_ok = if self.wildcard_subdomain {
            target_host == self.host || target_host.ends_with(&format!(".{}", self.host))
        } else {
            target_host == self.host
        };
        if !host_ok {
            return false;
        }
        let target_path = target.path().trim_end_matches('/');
        if self.path_prefix.is_empty() {
            return true;
        }
        if self.exact_path {
            target_path == self.path_prefix
                || target_path
                    .strip_prefix(&self.path_prefix)
                    .is_some_and(|rest| rest.starts_with('/'))
        } else {
            target_path == self.path_prefix
                || target_path
                    .strip_prefix(&self.path_prefix)
                    .is_some_and(|rest| rest.starts_with('/'))
        }
    }
}

fn normalize_host_str(host: &str) -> Option<String> {
    let trimmed = host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

pub fn normalize_target_host(target: &str) -> Option<String> {
    let trimmed = target.trim();
    if let Ok(u) = Url::parse(trimmed) {
        return u.host_str().and_then(normalize_host_str);
    }
    normalize_host_str(trimmed)
}

#[derive(Debug, Clone)]
struct ToolTargetPattern {
    tool_pat: Option<String>,
    scope: Option<ScopeRule>,
}

impl ToolTargetPattern {
    fn parse(raw: &str) -> Option<Self> {
        let t = raw.trim();
        if t.is_empty() {
            return None;
        }
        if let Some((tool, target)) = t.split_once(':') {
            if target.starts_with("//") {
                return Some(Self {
                    tool_pat: None,
                    scope: ScopeRule::parse(t),
                });
            }
            return Some(Self {
                tool_pat: Some(tool.to_string()),
                scope: if target == "*" {
                    None
                } else {
                    ScopeRule::parse(target)
                },
            });
        }
        Some(Self {
            tool_pat: Some(t.to_string()),
            scope: None,
        })
    }

    fn matches(&self, tool: &str, target: &str, class: ActionClass) -> bool {
        let class_str = format!("{:?}", class).to_lowercase();
        let tool_ok = match &self.tool_pat {
            None => true,
            Some(p) => p == "*" || p == tool || p == &class_str,
        };
        if !tool_ok {
            return false;
        }
        match &self.scope {
            None => true,
            Some(rule) => Url::parse(target).map(|u| rule.matches_url(&u)).unwrap_or(false),
        }
    }
}

pub struct CompiledPolicy {
    pub raw: GatewayPolicy,
    allow_rules: Vec<ScopeRule>,
    deny_rules: Vec<ScopeRule>,
    prod_rules: Vec<ToolTargetPattern>,
    approval_rules: Vec<ToolTargetPattern>,
}

impl CompiledPolicy {
    pub fn compile(p: GatewayPolicy) -> Self {
        Self {
            allow_rules: p.scope_allow.iter().filter_map(|s| ScopeRule::parse(s)).collect(),
            deny_rules: p.scope_deny.iter().filter_map(|s| ScopeRule::parse(s)).collect(),
            prod_rules: p
                .production_allow
                .iter()
                .filter_map(|s| ToolTargetPattern::parse(s))
                .collect(),
            approval_rules: p
                .approval_required
                .iter()
                .filter_map(|s| ToolTargetPattern::parse(s))
                .collect(),
            raw: p,
        }
    }

    /// Fail-closed scope check. Internal non-network actions targeting `"internal"` are allowed
    /// when not hitting external URLs; any URL target MUST match a parsed allow rule and NO deny rule.
    pub fn in_scope(&self, target: &str) -> bool {
        let trimmed = target.trim();
        if trimmed.is_empty() || trimmed == "internal" {
            return true;
        }
        let Ok(url) = Url::parse(trimmed) else {
            return false;
        };
        if self.deny_rules.iter().any(|r| r.matches_url(&url)) {
            return false;
        }
        if self.allow_rules.is_empty() {
            return false;
        }
        self.allow_rules.iter().any(|r| r.matches_url(&url))
    }

    pub fn prod_permitted(&self, tool: &str, target: &str, class: ActionClass) -> bool {
        self.prod_rules.iter().any(|r| r.matches(tool, target, class))
    }

    pub fn needs_approval(&self, tool: &str, target: &str, class: ActionClass) -> bool {
        self.approval_rules
            .iter()
            .any(|r| r.matches(tool, target, class))
    }

    pub fn tool_allowed(&self, role: AgentRole, tool: &str) -> bool {
        match self.raw.role_tools.get(role.as_str()) {
            None => false,
            Some(list) => list.iter().any(|t| t != "*" && t == tool),
        }
    }

    pub fn evaluate_with_key(
        &self,
        req: &ActionRequest,
        master_key: Option<&VaultMasterKey>,
    ) -> Decision {
        if !self.tool_allowed(req.agent, &req.tool) {
            return Decision::deny(format!(
                "tool '{}' not permitted for role {}",
                req.tool,
                req.agent.as_str()
            ));
        }

        if let Err(reason) = validate_outbound_target(
            &req.target,
            req.env,
            self.raw.block_private_ips_on_non_local,
        ) {
            return Decision::deny(reason);
        }

        if !req.class.allowed_on(req.env) {
            return Decision::deny(format!(
                "action class {:?} not allowed on {:?}",
                req.class, req.env
            ));
        }

        if req.class == ActionClass::Hostile && req.env != EnvironmentTag::Local {
            let valid = match (master_key, req.attestation.as_ref()) {
                (Some(mk), Some(att)) => att.verify(&req.target, mk.as_bytes()).unwrap_or(false),
                _ => false,
            };
            if !valid {
                return Decision::deny("hostile action requires valid signed scope attestation");
            }
        }

        if req.env == EnvironmentTag::Production
            && req.class != ActionClass::Read
            && !self.prod_permitted(&req.tool, &req.target, req.class)
        {
            return Decision::deny("production write not on allowlist");
        }

        if !self.in_scope(&req.target) {
            return Decision::deny(format!("target '{}' out of scope", req.target));
        }

        if self.needs_approval(&req.tool, &req.target, req.class) {
            return Decision::approval(format!("'{}' requires operator approval", req.tool));
        }

        Decision::allow()
    }

    pub fn evaluate(&self, req: &ActionRequest) -> Decision {
        self.evaluate_with_key(req, None)
    }
}

pub fn check_ip_allowed(
    ip: IpAddr,
    env: EnvironmentTag,
    block_private_non_local: bool,
) -> Result<(), String> {
    let canonical = match ip {
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => IpAddr::V6(v6),
        },
        v4 => v4,
    };

    match canonical {
        IpAddr::V4(v4) => {
            if v4.is_link_local() {
                return Err(format!("link-local address blocked: {}", ip));
            }
            if v4.is_multicast() || v4.is_broadcast() || v4.is_unspecified() {
                return Err(format!("special-use IPv4 address blocked: {}", ip));
            }
            if block_private_non_local
                && env != EnvironmentTag::Local
                && (v4.is_private() || v4.is_loopback() || is_cgnat_v4(v4))
            {
                return Err(format!(
                    "private/loopback address '{}' blocked on {:?} target",
                    ip, env
                ));
            }
        }
        IpAddr::V6(v6) => {
            if (v6.segments()[0] & 0xffc0) == 0xfe80 {
                return Err(format!("link-local IPv6 address blocked: {}", ip));
            }
            if v6.is_multicast() || v6.is_unspecified() {
                return Err(format!("special-use IPv6 address blocked: {}", ip));
            }
            if block_private_non_local
                && env != EnvironmentTag::Local
                && (v6.is_loopback() || v6.is_unique_local())
            {
                return Err(format!(
                    "private/loopback IPv6 '{}' blocked on {:?} target",
                    ip, env
                ));
            }
        }
    }
    Ok(())
}

fn is_cgnat_v4(v4: Ipv4Addr) -> bool {
    let o = v4.octets();
    o[0] == 100 && (o[1] & 0xc0) == 64
}

/// Validates target scheme, rejects embedded URL credentials, cloud metadata hostnames,
/// and literal private/loopback/link-local/IPv4-mapped IP addresses.
pub fn validate_outbound_target(
    target: &str,
    env: EnvironmentTag,
    block_private_non_local: bool,
) -> Result<(), String> {
    let trimmed = target.trim();
    if trimmed.is_empty() || trimmed == "internal" {
        return Ok(());
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("javascript:")
        || lower.starts_with("data:")
        || lower.starts_with("file:")
        || lower.starts_with("vbscript:")
    {
        return Err(format!("blocked unsafe target scheme in '{}'", trimmed));
    }
    let parsed =
        Url::parse(trimmed).map_err(|e| format!("invalid target URL '{}': {}", trimmed, e))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(format!("unsupported scheme '{}' in target URL", parsed.scheme()));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("URLs with embedded credentials are rejected".into());
    }
    let host = parsed
        .host_str()
        .and_then(normalize_host_str)
        .ok_or_else(|| "target URL missing host".to_string())?;
    if host == "metadata.google.internal"
        || host == "169.254.169.254"
        || host == "metadata.azure.com"
        || host == "metadata"
    {
        return Err(format!("cloud metadata endpoint blocked: {}", host));
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        check_ip_allowed(ip, env, block_private_non_local)?;
    } else if block_private_non_local
        && env != EnvironmentTag::Local
        && (host == "localhost"
            || host.ends_with(".localhost")
            || host.ends_with(".local")
            || host.ends_with(".internal"))
    {
        return Err(format!(
            "local/internal hostname '{}' blocked on {:?} target",
            host, env
        ));
    }
    Ok(())
}

/// Async SSRF defense verifying both literal URL rules and DNS-resolved IP addresses.
pub async fn validate_resolved_target(
    target: &str,
    env: EnvironmentTag,
    block_private_non_local: bool,
) -> Result<(), String> {
    validate_outbound_target(target, env, block_private_non_local)?;
    let trimmed = target.trim();
    if trimmed.is_empty() || trimmed == "internal" {
        return Ok(());
    }
    let Ok(parsed) = Url::parse(trimmed) else {
        return Ok(());
    };
    let Some(host) = parsed.host_str().and_then(normalize_host_str) else {
        return Ok(());
    };
    if host.parse::<IpAddr>().is_ok() {
        return Ok(());
    }
    let port = parsed.port_or_known_default().unwrap_or(443);
    if let Ok(addrs) = tokio::net::lookup_host((host.as_str(), port)).await {
        for addr in addrs {
            check_ip_allowed(addr.ip(), env, block_private_non_local)?;
        }
    }
    Ok(())
}

/// Scans tool parameters for secret-like material and returns redacted fingerprint labels only.
pub fn scan_for_secrets(params: &serde_json::Value) -> Vec<String> {
    let mut hits = Vec::new();
    let text = serde_json::to_string(params).unwrap_or_default();
    static PATTERNS: OnceLock<Vec<(&'static str, Regex)>> = OnceLock::new();
    let pats = PATTERNS.get_or_init(|| {
        [
            (
                "json-credential",
                r#"(?i)"?(api[_-]?key|secret|token|password|passwd|authorization)"?\s*[:=]\s*"?[A-Za-z0-9_\-\.]{16,}"?"#,
            ),
            ("bearer-token", r"(?i)bearer\s+[A-Za-z0-9_\-\.]{20,}"),
            ("openai-or-stripe-key", r"(?i)(sk|rk)-(proj-|live-|test-)?[A-Za-z0-9_\-]{18,}"),
            ("stripe-live-key", r"(?i)(sk_live|rk_live|pk_live)_[A-Za-z0-9]{16,}"),
            ("google-api-key", r"AIza[0-9A-Za-z\-_]{35}"),
            ("github-token", r"(ghp_[A-Za-z0-9]{24,}|github_pat_[A-Za-z0-9_]{30,})"),
            ("aws-access-key", r"AKIA[0-9A-Z]{16}"),
            ("jwt-token", r"eyJ[A-Za-z0-9_\-]{20,}\.[A-Za-z0-9_\-]{20,}"),
            ("pem-private-key", r"-----BEGIN [A-Z ]*PRIVATE KEY-----"),
            ("url-userinfo", r"https?://[^/\s:@]+:[^/\s@]+@"),
        ]
        .iter()
        .map(|(label, p)| (*label, Regex::new(p).unwrap()))
        .collect()
    });
    for (label, p) in pats {
        for m in p.find_iter(&text) {
            let digest = hex::encode(&Sha512::digest(m.as_str().as_bytes())[..4]);
            hits.push(format!("{label}[sha:{digest}]"));
        }
    }
    hits
}

pub type SecretRef = SecretHandle;
