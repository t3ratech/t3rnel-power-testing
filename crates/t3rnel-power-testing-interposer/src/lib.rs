//! Forward proxy recording request/response SHA-512 digests with gateway SSRF/scope controls,
//! authenticated control routes, host-bound vault injection, and header redaction.

use axum::{
    extract::{Query, State},
    http::{HeaderMap, Method, StatusCode, Uri},
    routing::get,
    Json, Router,
};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::Digest;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use t3rnel_power_testing_core::*;
use t3rnel_power_testing_gateway::{
    normalize_target_host, validate_resolved_target, CompiledPolicy, Gateway, GatewayPolicy,
    LockedSecretBroker, SecretBroker, StoreVaultBroker,
};
use t3rnel_power_testing_store::{self as store, Store};

#[derive(Debug, Clone)]
pub struct InterposerConfig {
    pub listen: String,
    pub default_upstream: Option<String>,
    pub max_body: usize,
    pub timeout: Duration,
    pub api_token: Option<String>,
    pub local_only: bool,
    pub env: EnvironmentTag,
    pub scope_allow: Vec<String>,
    pub scope_deny: Vec<String>,
    pub master_key: Option<VaultMasterKey>,
}

impl Default for InterposerConfig {
    fn default() -> Self {
        Self {
            listen: "127.0.0.1:8085".into(),
            default_upstream: None,
            max_body: 8 * 1024 * 1024,
            timeout: Duration::from_secs(60),
            api_token: None,
            local_only: false,
            env: EnvironmentTag::Staging,
            scope_allow: vec![],
            scope_deny: vec![],
            master_key: None,
        }
    }
}

#[derive(Clone)]
pub struct Interposer {
    pub store: Option<Store>,
    pub client: reqwest::Client,
    pub config: InterposerConfig,
    gateway: Arc<Gateway>,
    rules: Arc<tokio::sync::RwLock<Vec<Rule>>>,
    last_refresh: Arc<tokio::sync::RwLock<Option<Instant>>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Rule {
    pub id: i64,
    pub host: String,
    pub path_regex: Option<String>,
    pub headers: BTreeMap<String, String>,
    pub persona: Option<String>,
    pub enabled: bool,
}

impl Interposer {
    pub fn new(config: InterposerConfig, store: Option<Store>) -> Self {
        let client = reqwest::Client::builder()
            .timeout(config.timeout)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());

        let policy = CompiledPolicy::compile(GatewayPolicy::baseline(
            config.scope_allow.clone(),
            config.scope_deny.clone(),
        ));
        let secrets: Arc<dyn SecretBroker> = match (&store, &config.master_key) {
            (Some(st), Some(mk)) => Arc::new(StoreVaultBroker::new(st.clone(), mk.clone())),
            _ => Arc::new(LockedSecretBroker),
        };
        let mut gateway = Gateway::new(policy, secrets);
        if let Some(ref mk) = config.master_key {
            gateway = gateway.with_master_key(mk.clone());
        }

        Self {
            store,
            client,
            config,
            gateway: Arc::new(gateway),
            rules: Default::default(),
            last_refresh: Default::default(),
        }
    }

    pub fn router(self: Arc<Self>) -> Router {
        Router::new()
            .fallback(proxy_handler)
            .route("/interposer/health", get(health))
            .route("/interposer/rules", get(list_rules).post(add_rule))
            .route("/interposer/log", get(log))
            .with_state(self)
    }

    pub async fn serve(self: Arc<Self>) -> anyhow::Result<()> {
        if self.config.api_token.is_none()
            && !(self.config.local_only && is_loopback_bind(&self.config.listen))
        {
            anyhow::bail!(
                "refusing to start interposer without api_token unless local_only is set on a loopback bind"
            );
        }
        let listener = tokio::net::TcpListener::bind(&self.config.listen).await?;
        tracing::info!("interposer listening on {}", self.config.listen);
        axum::serve(listener, self.router()).await?;
        Ok(())
    }

    pub async fn refresh_rules(&self) {
        if let Some(st) = &self.store {
            if let Ok(rows) = store::interposer::list_enabled_rules(st).await {
                let mapped: Vec<Rule> = rows
                    .into_iter()
                    .map(|r| Rule {
                        id: r.id,
                        host: r.host,
                        path_regex: r.path_regex,
                        headers: serde_json::from_value(r.headers).unwrap_or_default(),
                        persona: r.persona,
                        enabled: r.enabled,
                    })
                    .collect();
                *self.rules.write().await = mapped;
                *self.last_refresh.write().await = Some(Instant::now());
            }
        }
    }

    async fn refresh_rules_maybe(&self) {
        let stale = {
            let guard = self.last_refresh.read().await;
            guard.map(|t| t.elapsed() >= Duration::from_secs(5)).unwrap_or(true)
        };
        if stale {
            self.refresh_rules().await;
        }
    }

    async fn match_rule(&self, host: &str, path: &str) -> Option<Rule> {
        let norm_host = normalize_target_host(host)?;
        let rules = self.rules.read().await;
        for r in rules.iter() {
            if !r.enabled || !host_matches(&r.host, &norm_host) {
                continue;
            }
            if let Some(re) = &r.path_regex {
                if let Ok(regex) = Regex::new(re) {
                    if !regex.is_match(path) {
                        continue;
                    }
                }
            }
            return Some(r.clone());
        }
        None
    }

    async fn resolve_secret(&self, value: &str, target_url: &str) -> Result<String, StatusCode> {
        if let Some(name) = value.strip_prefix("$VAULT:") {
            let trimmed = name.trim();
            if trimmed.is_empty() {
                return Err(StatusCode::BAD_REQUEST);
            }
            let injected = self
                .gateway
                .inject_secrets_for_target(
                    &json!({ "val": format!("$secret:{}", trimmed) }),
                    &[trimmed.to_string()],
                    Some(target_url),
                )
                .await
                .map_err(|_| StatusCode::FORBIDDEN)?;
            return injected
                .get("val")
                .and_then(|v| v.as_str())
                .map(String::from)
                .ok_or(StatusCode::FORBIDDEN);
        }
        Ok(value.to_string())
    }
}

fn require_control_auth(i: &Interposer, headers: &HeaderMap) -> Result<(), StatusCode> {
    if let Some(expected) = &i.config.api_token {
        let provided = headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.strip_prefix("Bearer ").or_else(|| s.strip_prefix("bearer ")))
            .unwrap_or("");
        if constant_time_eq(provided.as_bytes(), expected.as_bytes()) {
            return Ok(());
        }
        return Err(StatusCode::UNAUTHORIZED);
    }
    if i.config.local_only && is_loopback_bind(&i.config.listen) {
        return Ok(());
    }
    Err(StatusCode::UNAUTHORIZED)
}

fn host_matches(pattern: &str, host: &str) -> bool {
    let pat = pattern.trim().trim_end_matches('.').to_ascii_lowercase();
    if pat.is_empty() || pat == "*" {
        return false;
    }
    if pat == host {
        return true;
    }
    if let Some(suffix) = pat.strip_prefix("*.") {
        return !suffix.is_empty() && (host == suffix || host.ends_with(&format!(".{}", suffix)));
    }
    false
}

fn redact_headers_map(iter: impl Iterator<Item = (String, String)>) -> Value {
    let mut out = BTreeMap::new();
    for (k, v) in iter {
        let lower = k.to_ascii_lowercase();
        let val = if matches!(
            lower.as_str(),
            "authorization"
                | "proxy-authorization"
                | "cookie"
                | "set-cookie"
                | "x-api-key"
                | "x-auth-token"
        ) {
            "[REDACTED]".to_string()
        } else {
            v
        };
        out.insert(k, val);
    }
    serde_json::to_value(out).unwrap_or_default()
}

async fn health() -> Json<Value> {
    Json(json!({ "status": "ok", "service": "interposer" }))
}

async fn list_rules(
    State(i): State<Arc<Interposer>>,
    headers: HeaderMap,
) -> Result<Json<Value>, StatusCode> {
    require_control_auth(&i, &headers)?;
    i.refresh_rules_maybe().await;
    let rules = i.rules.read().await.clone();
    Ok(Json(json!({ "rules": rules })))
}

#[derive(Deserialize)]
struct AddRule {
    host: String,
    #[serde(default)]
    path_regex: Option<String>,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    #[serde(default)]
    persona: Option<String>,
}

async fn add_rule(
    State(i): State<Arc<Interposer>>,
    headers: HeaderMap,
    Json(b): Json<AddRule>,
) -> Result<Json<Value>, StatusCode> {
    require_control_auth(&i, &headers)?;
    let host_trim = b.host.trim();
    if host_trim.is_empty()
        || host_trim == "*"
        || host_trim == "*.*"
        || host_trim.contains('/')
        || host_trim.contains(char::is_whitespace)
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    if let Some(st) = &i.store {
        let row = store::interposer::add_rule(
            st,
            host_trim,
            b.path_regex.as_deref(),
            &b.headers,
            b.persona.as_deref(),
        )
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        i.refresh_rules().await;
        return Ok(Json(json!({ "ok": true, "rule": row })));
    }
    Ok(Json(json!({ "ok": false, "error": "store unavailable" })))
}

#[derive(Deserialize)]
struct LogQuery {
    #[serde(default)]
    run_id: Option<String>,
    #[serde(default)]
    url_contains: Option<String>,
    #[serde(default = "default_limit")]
    limit: i64,
}

fn default_limit() -> i64 {
    100
}

async fn log(
    State(i): State<Arc<Interposer>>,
    headers: HeaderMap,
    Query(q): Query<LogQuery>,
) -> Result<Json<Value>, StatusCode> {
    require_control_auth(&i, &headers)?;
    let st = i.store.as_ref().ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    let mut rows = store::interposer::list_requests(st, q.limit.clamp(1, 500))
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    if let Some(rid_str) = &q.run_id {
        let rid = RunId::parse(rid_str).map_err(|_| StatusCode::BAD_REQUEST)?;
        rows.retain(|r| r.run_id == Some(rid));
    }
    if let Some(pat) = &q.url_contains {
        let low = pat.to_lowercase();
        rows.retain(|r| r.url.to_lowercase().contains(&low));
    }
    Ok(Json(json!({ "requests": rows })))
}

async fn proxy_handler(
    State(i): State<Arc<Interposer>>,
    req: axum::extract::Request,
) -> Result<axum::response::Response, StatusCode> {
    let (parts, body) = req.into_parts();
    let method = parts.method.clone();
    let uri = parts.uri.clone();

    let (target_url, host_header) = resolve_target(&uri, &parts.headers, &i.config)?;
    if !i.config.scope_allow.is_empty() && !i.gateway.policy().in_scope(&target_url) {
        return Err(StatusCode::FORBIDDEN);
    }
    if validate_resolved_target(&target_url, i.config.env, true)
        .await
        .is_err()
    {
        return Err(StatusCode::FORBIDDEN);
    }

    let bytes = axum::body::to_bytes(body, i.config.max_body)
        .await
        .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?;

    let host = host_header
        .or_else(|| {
            url::Url::parse(&target_url)
                .ok()
                .and_then(|u| u.host_str().map(String::from))
        })
        .unwrap_or_default();
    let path = uri.path().to_string();
    i.refresh_rules_maybe().await;
    let rule = i.match_rule(&host, &path).await;

    let m = Method::from_bytes(method.as_str().as_bytes()).unwrap_or(Method::GET);
    let mut out = i.client.request(m, &target_url);
    for (k, v) in &parts.headers {
        let kn = k.as_str();
        if matches!(
            kn,
            "host"
                | "connection"
                | "content-length"
                | "transfer-encoding"
                | "proxy-authorization"
                | "proxy-connection"
        ) {
            continue;
        }
        if let Ok(vs) = v.to_str() {
            out = out.header(kn, vs);
        }
    }

    let mut injected_persona: Option<String> = None;
    if let Some(r) = &rule {
        for (k, v) in &r.headers {
            let resolved = i.resolve_secret(v, &target_url).await?;
            out = out.header(k, resolved);
        }
        injected_persona = r.persona.clone();
    }
    if !bytes.is_empty() {
        out = out.body(bytes.to_vec());
    }

    let start = Instant::now();
    let resp = out.send().await.map_err(|e| {
        tracing::warn!("interposer upstream error: {}", e);
        StatusCode::BAD_GATEWAY
    })?;
    let duration_ms = start.elapsed().as_millis() as i32;
    let status = resp.status().as_u16();
    let resp_headers: Vec<(String, String)> = resp
        .headers()
        .iter()
        .filter_map(|(k, v)| v.to_str().ok().map(|s| (k.to_string(), s.to_string())))
        .collect();
    let resp_body = resp.bytes().await.unwrap_or_default();

    if let Some(st) = &i.store {
        let req_headers = redact_headers_map(
            parts
                .headers
                .iter()
                .filter_map(|(k, v)| v.to_str().ok().map(|s| (k.to_string(), s.to_string()))),
        );
        let resp_headers_v = redact_headers_map(resp_headers.iter().cloned());
        let req_sha = hex::encode(sha2::Sha512::digest(&bytes));
        let resp_sha = hex::encode(sha2::Sha512::digest(&resp_body));
        if let Err(e) = store::interposer::record_request(
            st,
            None,
            None,
            injected_persona.as_deref(),
            method.as_str(),
            &target_url,
            &req_headers,
            Some(&req_sha),
            Some(status as i32),
            &resp_headers_v,
            Some(&resp_sha),
            duration_ms,
            None,
        )
        .await
        {
            tracing::warn!("failed to record interposer request: {e}");
        }
    }

    let mut builder = axum::response::Response::builder().status(status);
    for (k, v) in &resp_headers {
        if matches!(
            k.to_lowercase().as_str(),
            "transfer-encoding" | "connection" | "content-length"
        ) {
            continue;
        }
        builder = builder.header(k, v);
    }
    builder
        .body(axum::body::Body::from(resp_body.to_vec()))
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

fn resolve_target(
    uri: &Uri,
    headers: &HeaderMap,
    config: &InterposerConfig,
) -> Result<(String, Option<String>), StatusCode> {
    if let Some(auth) = uri.authority() {
        let scheme = uri.scheme_str().unwrap_or("http");
        if !matches!(scheme, "http" | "https") {
            return Err(StatusCode::FORBIDDEN);
        }
        let url = format!(
            "{}://{}{}",
            scheme,
            auth,
            uri.path_and_query().map(|p| p.as_str()).unwrap_or("/")
        );
        return Ok((url, Some(auth.host().to_string())));
    }
    let _host = headers
        .get("host")
        .and_then(|v| v.to_str().ok())
        .ok_or(StatusCode::BAD_REQUEST)?;
    let upstream = config.default_upstream.clone().ok_or(StatusCode::BAD_REQUEST)?;
    let url = format!(
        "{}{}{}",
        upstream.trim_end_matches('/'),
        if uri.path().starts_with('/') { "" } else { "/" },
        uri.path_and_query().map(|p| p.as_str()).unwrap_or("/")
    );
    Ok((url, None))
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{extract::Request, routing::get, Router};

    #[test]
    fn host_matches_exact_and_subdomain_and_rejects_wildcards() {
        assert!(!host_matches("*", "api.example.com"));
        assert!(!host_matches("", "api.example.com"));
        assert!(!host_matches("*.", "api.example.com"));
        assert!(host_matches("api.example.com.", "api.example.com"));
        assert!(host_matches("*.example.com", "sub.api.example.com"));
        assert!(host_matches("*.example.com", "example.com"));
        assert!(!host_matches("*.example.com", "evil-example.com"));
    }

    #[test]
    fn redact_headers_masks_sensitive_keys_case_insensitively() {
        let map = redact_headers_map(
            vec![
                ("Authorization".into(), "Bearer secret-jwt".into()),
                ("Cookie".into(), "sid=topsecret".into()),
                ("Set-Cookie".into(), "sid=abc; HttpOnly".into()),
                ("X-API-Key".into(), "key-123".into()),
                ("X-Auth-Token".into(), "tok-456".into()),
                ("Content-Type".into(), "application/json".into()),
            ]
            .into_iter(),
        );
        assert_eq!(map["Authorization"], "[REDACTED]");
        assert_eq!(map["Cookie"], "[REDACTED]");
        assert_eq!(map["Set-Cookie"], "[REDACTED]");
        assert_eq!(map["X-API-Key"], "[REDACTED]");
        assert_eq!(map["X-Auth-Token"], "[REDACTED]");
        assert_eq!(map["Content-Type"], "application/json");
    }

    #[tokio::test]
    async fn resolve_secret_rejects_empty_vault_ref_and_passes_plain_values() {
        let i = Interposer::new(InterposerConfig::default(), None);
        assert_eq!(
            i.resolve_secret("plain-header-value", "https://example.com/")
                .await
                .unwrap(),
            "plain-header-value"
        );
        assert_eq!(
            i.resolve_secret("$VAULT:   ", "https://example.com/")
                .await
                .unwrap_err(),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            i.resolve_secret("$VAULT:api_token", "https://example.com/")
                .await
                .unwrap_err(),
            StatusCode::FORBIDDEN
        );
    }

    #[tokio::test]
    async fn control_routes_enforce_bearer_auth_and_reject_wildcards() {
        let cfg = InterposerConfig {
            api_token: Some("interposer-secret".into()),
            ..Default::default()
        };
        let i = Arc::new(Interposer::new(cfg, None));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, i.router()).await;
        });

        let client = reqwest::Client::new();
        let base = format!("http://{addr}");

        let health = client.get(format!("{base}/interposer/health")).send().await.unwrap();
        assert_eq!(health.status(), reqwest::StatusCode::OK);

        let unauth = client.get(format!("{base}/interposer/rules")).send().await.unwrap();
        assert_eq!(unauth.status(), reqwest::StatusCode::UNAUTHORIZED);

        let rules = client
            .get(format!("{base}/interposer/rules"))
            .bearer_auth("interposer-secret")
            .send()
            .await
            .unwrap();
        assert_eq!(rules.status(), reqwest::StatusCode::OK);

        for bad_host in ["*", "*.*", "https://evil.com/path", "bad host"] {
            let resp = client
                .post(format!("{base}/interposer/rules"))
                .bearer_auth("interposer-secret")
                .json(&json!({ "host": bad_host }))
                .send()
                .await
                .unwrap();
            assert_eq!(resp.status(), reqwest::StatusCode::BAD_REQUEST);
        }
    }

    #[tokio::test]
    async fn forward_proxy_round_trip_injects_rule_headers_in_local_mode() {
        let upstream = Router::new().route(
            "/hello",
            get(|req: Request| async move {
                let injected = req
                    .headers()
                    .get("x-persona-role")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("none")
                    .to_string();
                injected
            }),
        );
        let up_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up_addr = up_listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(up_listener, upstream).await;
        });

        let up_base = format!("http://{up_addr}");
        let cfg = InterposerConfig {
            local_only: true,
            env: EnvironmentTag::Local,
            scope_allow: vec![up_base.clone()],
            ..Default::default()
        };
        let i = Arc::new(Interposer::new(cfg, None));
        *i.last_refresh.write().await = Some(Instant::now());
        i.rules.write().await.push(Rule {
            id: 1,
            host: "127.0.0.1".into(),
            path_regex: Some("^/hello$".into()),
            headers: BTreeMap::from([("x-persona-role".into(), "buyer".into())]),
            persona: Some("buyer".into()),
            enabled: true,
        });

        let proxy_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_addr = proxy_listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(proxy_listener, i.router()).await;
        });

        let client = reqwest::Client::builder()
            .proxy(reqwest::Proxy::http(format!("http://{proxy_addr}")).unwrap())
            .build()
            .unwrap();
        let resp = client.get(format!("{up_base}/hello")).send().await.unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::OK);
        assert_eq!(resp.text().await.unwrap(), "buyer");
    }
}
