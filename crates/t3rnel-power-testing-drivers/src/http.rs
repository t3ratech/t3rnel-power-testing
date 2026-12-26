//! HTTP harness for API surfaces, journey API steps, and backend evidence logging.

use futures::Future;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use url::Url;

const MAX_HTTP_BODY_BYTES: usize = 16 * 1024 * 1024;
const MAX_REDIRECT_HOPS: usize = 5;
/// Sent on every request so the target can recognise authorised test traffic; edges that
/// drop requests with no User-Agent would otherwise refuse the harness outright.
pub const HARNESS_USER_AGENT: &str = "t3pt/0.1 (T3rnel Power Testing; authorised test traffic)";
/// JSON keys a login response uses for its session bearer token.
const BEARER_KEYS: [&str; 5] = ["token", "access_token", "accessToken", "jwt", "id_token"];

pub type UrlValidator =
    Arc<dyn Fn(String) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send>> + Send + Sync>;

#[derive(Clone)]
pub struct HttpHarness {
    client: reqwest::Client,
    jars: Arc<tokio::sync::Mutex<BTreeMap<String, CookieJar>>>,
    /// Session bearer tokens captured from login responses, keyed by (persona, host): a
    /// token is only ever replayed to the host that issued it.
    bearers: Arc<tokio::sync::Mutex<BTreeMap<(String, String), String>>>,
    default_headers: BTreeMap<String, String>,
    log: Arc<tokio::sync::Mutex<Vec<RequestRecord>>>,
    validator: Option<UrlValidator>,
}

impl std::fmt::Debug for HttpHarness {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpHarness")
            .field("has_validator", &self.validator.is_some())
            .finish()
    }
}

#[derive(Debug, Clone, Default)]
struct CookieJar {
    cookies: Vec<CookieEntry>,
}

#[derive(Debug, Clone)]
struct CookieEntry {
    name: String,
    value: String,
    domain: String,
    path: String,
    host_only: bool,
}

impl CookieJar {
    fn insert(&mut self, entry: CookieEntry) {
        if let Some(existing) = self.cookies.iter_mut().find(|c| {
            c.name == entry.name && c.domain == entry.domain && c.path == entry.path
        }) {
            existing.value = entry.value;
            existing.host_only = entry.host_only;
        } else {
            self.cookies.push(entry);
        }
    }

    fn header_for(&self, url: &Url) -> Option<String> {
        let host = url.host_str()?.trim_end_matches('.').to_ascii_lowercase();
        let req_path = if url.path().is_empty() { "/" } else { url.path() };
        let pairs: Vec<String> = self
            .cookies
            .iter()
            .filter(|c| domain_matches(&host, &c.domain, c.host_only) && path_matches(req_path, &c.path))
            .map(|c| format!("{}={}", c.name, c.value))
            .collect();
        if pairs.is_empty() {
            None
        } else {
            Some(pairs.join("; "))
        }
    }
}

fn domain_matches(req_host: &str, cookie_domain: &str, host_only: bool) -> bool {
    let cd = cookie_domain.trim_start_matches('.').trim_end_matches('.').to_ascii_lowercase();
    if cd.is_empty() {
        return false;
    }
    if req_host == cd {
        return true;
    }
    if host_only {
        return false;
    }
    req_host.ends_with(&format!(".{cd}"))
}

fn path_matches(req_path: &str, cookie_path: &str) -> bool {
    if cookie_path.is_empty() || cookie_path == "/" {
        return true;
    }
    if req_path == cookie_path {
        return true;
    }
    if let Some(rest) = req_path.strip_prefix(cookie_path) {
        cookie_path.ends_with('/') || rest.starts_with('/')
    } else {
        false
    }
}

/// A session bearer token from a login-style JSON response: at the top level, under `data`, or in
/// the result of an MCP tool call.
fn extract_bearer(body: &[u8]) -> Option<String> {
    let v: Value = serde_json::from_slice(body).ok()?;
    let find = |o: &Value| {
        BEARER_KEYS.iter().find_map(|k| {
            o.get(*k)
                .and_then(Value::as_str)
                .filter(|t| t.len() >= 16 && !t.contains(char::is_whitespace))
                .map(String::from)
        })
    };
    let find = |o: &Value| find(o).or_else(|| o.get("data").and_then(find));
    find(&v).or_else(|| {
        let result = v.get("result")?;
        result.get("structuredContent").and_then(find).or_else(|| {
            result.get("content")?.as_array()?.iter().find_map(|part| {
                find(&serde_json::from_str(part.get("text")?.as_str()?).ok()?)
            })
        })
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RequestRecord {
    pub ts_ms: u64,
    pub persona: Option<String>,
    pub method: String,
    pub url: String,
    pub status: Option<u16>,
    pub duration_ms: u64,
    pub request_body_sha: Option<String>,
    pub response_sha: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
    pub duration_ms: u64,
    pub url: String,
}

impl HttpResponse {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }
    pub fn json(&self) -> Result<Value, serde_json::Error> {
        serde_json::from_slice(&self.body)
    }
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(&name.to_lowercase()).map(|s| s.as_str())
    }
}

#[derive(Debug, Clone)]
pub struct RequestSpec {
    pub method: String,
    pub url: String,
    pub headers: BTreeMap<String, String>,
    pub body: Option<Vec<u8>>,
    pub persona: Option<String>,
    pub timeout_ms: Option<u64>,
    pub follow_redirects: bool,
}

impl RequestSpec {
    pub fn get(url: impl Into<String>) -> Self {
        Self {
            method: "GET".into(),
            url: url.into(),
            headers: Default::default(),
            body: None,
            persona: None,
            timeout_ms: None,
            follow_redirects: false,
        }
    }

    pub fn post_json(url: impl Into<String>, body: &Value) -> Self {
        let mut s = Self::get(url);
        s.method = "POST".into();
        s.headers
            .insert("content-type".into(), "application/json".into());
        s.body = Some(serde_json::to_vec(body).unwrap_or_default());
        s
    }

    pub fn with_persona(mut self, p: impl Into<String>) -> Self {
        self.persona = Some(p.into());
        self
    }

    pub fn with_header(mut self, k: impl Into<String>, v: impl Into<String>) -> Self {
        self.headers.insert(k.into().to_lowercase(), v.into());
        self
    }
}

impl HttpHarness {
    pub fn new() -> Self {
        Self {
            client: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .user_agent(HARNESS_USER_AGENT)
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
            jars: Default::default(),
            bearers: Default::default(),
            default_headers: Default::default(),
            log: Default::default(),
            validator: None,
        }
    }

    pub fn with_validator(mut self, validator: UrlValidator) -> Self {
        self.validator = Some(validator);
        self
    }

    pub fn with_header(mut self, k: impl Into<String>, v: impl Into<String>) -> Self {
        self.default_headers.insert(k.into().to_lowercase(), v.into());
        self
    }

    pub async fn seed_cookies(&self, persona: &str, cookies: &[(String, String, String)]) {
        let mut jars = self.jars.lock().await;
        let jar = jars.entry(persona.to_string()).or_default();
        for (n, v, d) in cookies {
            jar.insert(CookieEntry {
                name: n.clone(),
                value: v.clone(),
                domain: d.trim_start_matches('.').to_ascii_lowercase(),
                path: "/".into(),
                host_only: !d.starts_with('.'),
            });
        }
    }

    /// The bearer token captured for `persona` on `host`, if any (used to redact it from output).
    pub async fn bearer_for(&self, persona: &str, host: &str) -> Option<String> {
        self.bearers
            .lock()
            .await
            .get(&(persona.to_string(), host.to_ascii_lowercase()))
            .cloned()
    }

    async fn validate_url(&self, raw_url: &str) -> Result<Url, HarnessError> {
        let parsed = Url::parse(raw_url.trim())
            .map_err(|e| HarnessError::BadSpec(format!("invalid url '{}': {e}", raw_url)))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(HarnessError::BadSpec(format!(
                "unsupported url scheme '{}'",
                parsed.scheme()
            )));
        }
        if !parsed.username().is_empty() || parsed.password().is_some() {
            return Err(HarnessError::BadSpec("userinfo in URL is forbidden".into()));
        }
        if let Some(validator) = &self.validator {
            validator(parsed.to_string())
                .await
                .map_err(HarnessError::BadSpec)?;
        }
        Ok(parsed)
    }

    pub async fn send(&self, spec: RequestSpec) -> Result<HttpResponse, HarnessError> {
        let start = std::time::Instant::now();
        let mut current_url = self.validate_url(&spec.url).await?;
        let mut current_method: reqwest::Method = spec
            .method
            .parse()
            .map_err(|_| HarnessError::BadSpec(format!("invalid HTTP method '{}'", spec.method)))?;
        let mut current_body = spec.body.clone();
        let timeout = spec.timeout_ms.unwrap_or(30_000);
        let initial_host = current_url.host_str().unwrap_or("").to_string();

        for hop in 0..=MAX_REDIRECT_HOPS {
            let mut req = self.client.request(current_method.clone(), current_url.as_str());
            for (k, v) in &self.default_headers {
                req = req.header(k, v);
            }
            for (k, v) in &spec.headers {
                let is_cross_host = current_url.host_str().unwrap_or("") != initial_host;
                if is_cross_host && (k.eq_ignore_ascii_case("authorization") || k.eq_ignore_ascii_case("cookie")) {
                    continue;
                }
                req = req.header(k, v);
            }
            if let Some(p) = &spec.persona {
                let jars = self.jars.lock().await;
                if let Some(jar) = jars.get(p) {
                    if let Some(cookie_header) = jar.header_for(&current_url) {
                        req = req.header("cookie", cookie_header);
                    }
                }
                drop(jars);
                let has_auth = spec.headers.keys().any(|k| k.eq_ignore_ascii_case("authorization"));
                let host = current_url.host_str().unwrap_or("").to_ascii_lowercase();
                if !has_auth && host == initial_host.to_ascii_lowercase() {
                    if let Some(tok) = self.bearer_for(p, &host).await {
                        req = req.header("authorization", format!("Bearer {tok}"));
                    }
                }
            }
            if let Some(body) = current_body.as_ref() {
                req = req.body(body.clone());
            }
            req = req.timeout(Duration::from_millis(timeout));

            let resp = match req.send().await {
                Ok(r) => r,
                Err(e) => {
                    let duration_ms = start.elapsed().as_millis() as u64;
                    let err_str = e.to_string();
                    let rec = RequestRecord {
                        ts_ms: now_ms(),
                        persona: spec.persona.clone(),
                        method: current_method.to_string(),
                        url: current_url.to_string(),
                        status: None,
                        duration_ms,
                        request_body_sha: current_body.as_ref().map(|b| sha512_short(b)),
                        response_sha: None,
                        error: Some(err_str.clone()),
                    };
                    self.push_log(rec).await;
                    return Err(HarnessError::Transport(err_str));
                }
            };

            let status = resp.status().as_u16();
            if let Some(p) = &spec.persona {
                let set_cookies: Vec<CookieEntry> = resp
                    .headers()
                    .get_all("set-cookie")
                    .iter()
                    .filter_map(|v| v.to_str().ok())
                    .filter_map(|sc| parse_set_cookie(sc, &current_url))
                    .collect();
                if !set_cookies.is_empty() {
                    let mut jars = self.jars.lock().await;
                    let jar = jars.entry(p.clone()).or_default();
                    for c in set_cookies {
                        jar.insert(c);
                    }
                }
            }

            let is_redirect = matches!(status, 301 | 302 | 303 | 307 | 308);
            if spec.follow_redirects && is_redirect && hop < MAX_REDIRECT_HOPS {
                if let Some(loc) = resp.headers().get("location").and_then(|v| v.to_str().ok()) {
                    let next = current_url
                        .join(loc.trim())
                        .map_err(|e| HarnessError::BadSpec(format!("bad redirect location: {e}")))?;
                    let validated = self.validate_url(next.as_str()).await?;
                    if status == 303 || ((status == 301 || status == 302) && current_method == reqwest::Method::POST) {
                        current_method = reqwest::Method::GET;
                        current_body = None;
                    }
                    current_url = validated;
                    continue;
                }
            }

            let headers: BTreeMap<String, String> = resp
                .headers()
                .iter()
                .map(|(k, v)| (k.to_string().to_lowercase(), v.to_str().unwrap_or("").to_string()))
                .collect();
            let final_url = resp.url().to_string();
            let raw_bytes = resp
                .bytes()
                .await
                .map_err(|e| HarnessError::Transport(e.to_string()))?;
            if raw_bytes.len() > MAX_HTTP_BODY_BYTES {
                return Err(HarnessError::Transport(format!(
                    "response body {} bytes exceeds {} limit",
                    raw_bytes.len(),
                    MAX_HTTP_BODY_BYTES
                )));
            }
            let body = raw_bytes.to_vec();
            if let (Some(p), true) = (&spec.persona, (200..300).contains(&status)) {
                if let Some(tok) = extract_bearer(&body) {
                    let host = current_url.host_str().unwrap_or("").to_ascii_lowercase();
                    self.bearers.lock().await.insert((p.clone(), host), tok);
                }
            }
            let duration_ms = start.elapsed().as_millis() as u64;
            let rec = RequestRecord {
                ts_ms: now_ms(),
                persona: spec.persona.clone(),
                method: current_method.to_string(),
                url: final_url.clone(),
                status: Some(status),
                duration_ms,
                request_body_sha: current_body.as_ref().map(|b| sha512_short(b)),
                response_sha: Some(sha512_short(&body)),
                error: None,
            };
            self.push_log(rec).await;
            return Ok(HttpResponse {
                status,
                headers,
                body,
                duration_ms,
                url: final_url,
            });
        }

        Err(HarnessError::Transport("too many redirects".into()))
    }

    async fn push_log(&self, rec: RequestRecord) {
        let mut log = self.log.lock().await;
        if log.len() >= 10_000 {
            log.remove(0);
        }
        log.push(rec);
    }

    pub async fn request_log(&self, since_ts_ms: Option<u64>) -> Vec<RequestRecord> {
        let log = self.log.lock().await;
        match since_ts_ms {
            Some(t) => log.iter().filter(|r| r.ts_ms > t).cloned().collect(),
            None => log.clone(),
        }
    }

    pub async fn clear_log(&self) {
        self.log.lock().await.clear();
    }
}

fn parse_set_cookie(sc: &str, origin: &Url) -> Option<CookieEntry> {
    let mut parts = sc.split(';');
    let nv = parts.next()?;
    let (n, v) = nv.split_once('=')?;
    let origin_host = origin.host_str()?.trim_end_matches('.').to_ascii_lowercase();
    let mut domain = None;
    let mut path = "/".to_string();
    for attr in parts {
        let a = attr.trim();
        if let Some((k, val)) = a.split_once('=') {
            if k.eq_ignore_ascii_case("domain") {
                let d = val.trim().trim_start_matches('.').trim_end_matches('.').to_ascii_lowercase();
                if domain_matches(&origin_host, &d, false) {
                    domain = Some(d);
                } else {
                    return None;
                }
            } else if k.eq_ignore_ascii_case("path") && val.trim().starts_with('/') {
                path = val.trim().to_string();
            }
        }
    }
    let host_only = domain.is_none();
    Some(CookieEntry {
        name: n.trim().to_string(),
        value: v.trim().to_string(),
        domain: domain.unwrap_or(origin_host),
        path,
        host_only,
    })
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl Default for HttpHarness {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum HarnessError {
    #[error("transport: {0}")]
    Transport(String),
    #[error("bad spec: {0}")]
    BadSpec(String),
}

fn sha512_short(b: &[u8]) -> String {
    use sha2::Digest;
    hex::encode(&sha2::Sha512::digest(b)[..32])
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        extract::Request,
        http::{header, StatusCode},
        response::IntoResponse,
        routing::{get, post},
        Router,
    };

    #[test]
    fn a_login_token_is_found_in_plain_and_mcp_replies() {
        let token = "abcdefghijklmnop.qrst";
        let inner = serde_json::json!({ "token": token });
        for reply in [
            inner.clone(),
            serde_json::json!({ "data": inner }),
            serde_json::json!({ "jsonrpc": "2.0", "id": 1, "result": { "structuredContent": inner } }),
            serde_json::json!({ "jsonrpc": "2.0", "id": 1, "result": {
                "content": [{ "type": "text", "text": "Signed in" }, { "type": "text", "text": inner.to_string() }]
            } }),
        ] {
            assert_eq!(extract_bearer(reply.to_string().as_bytes()).as_deref(), Some(token), "{reply}");
        }
        let none = serde_json::json!({ "result": { "content": [{ "type": "text", "text": "no token here" }] } });
        assert_eq!(extract_bearer(none.to_string().as_bytes()), None);
    }

    #[test]
    fn domain_and_path_matching_follow_rfc_boundaries() {
        assert!(domain_matches("example.com", "example.com", true));
        assert!(!domain_matches("sub.example.com", "example.com", true));
        assert!(domain_matches("sub.example.com", ".example.com", false));
        assert!(!domain_matches("evil-example.com", ".example.com", false));

        assert!(path_matches("/api/v1/users", "/api"));
        assert!(path_matches("/api", "/api"));
        assert!(!path_matches("/apiv1/users", "/api"));
    }

    #[tokio::test]
    async fn rejects_non_http_schemes_and_userinfo_in_urls() {
        let h = HttpHarness::new();
        assert!(matches!(
            h.send(RequestSpec::get("file:///etc/passwd")).await,
            Err(HarnessError::BadSpec(_))
        ));
        assert!(matches!(
            h.send(RequestSpec::get("https://user:pass@example.com/")).await,
            Err(HarnessError::BadSpec(_))
        ));
    }

    #[tokio::test]
    async fn send_persists_persona_cookies_logs_sha512_and_validates_redirects() {
        let app = Router::new()
            .route(
                "/login",
                post(|| async {
                    (
                        StatusCode::OK,
                        [(header::SET_COOKIE, "sid=abc123; Path=/app; HttpOnly")],
                        "logged-in",
                    )
                }),
            )
            .route(
                "/app/profile",
                get(|req: Request| async move {
                    let cookie = req
                        .headers()
                        .get(header::COOKIE)
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_string();
                    cookie
                }),
            )
            .route(
                "/redir",
                get(|| async {
                    (
                        StatusCode::FOUND,
                        [(header::LOCATION, "/app/profile")],
                        "",
                    )
                        .into_response()
                }),
            )
            .route(
                "/redir-evil",
                get(|| async {
                    (
                        StatusCode::FOUND,
                        [(header::LOCATION, "https://blocked.example/steal")],
                        "",
                    )
                        .into_response()
                }),
            );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let base = format!("http://{addr}");
        let validator: UrlValidator = Arc::new(|url| {
            Box::pin(async move {
                if url.contains("blocked.example") {
                    Err("blocked host".into())
                } else {
                    Ok(())
                }
            })
        });
        let h = HttpHarness::new().with_validator(validator);

        let login_resp = h
            .send(RequestSpec::post_json(format!("{base}/login"), &serde_json::json!({"u": "a"})).with_persona("alice"))
            .await
            .expect("login");
        assert_eq!(login_resp.status, 200);

        let mut redir_spec = RequestSpec::get(format!("{base}/redir")).with_persona("alice");
        redir_spec.follow_redirects = true;
        let prof = h.send(redir_spec).await.expect("follow redirect");
        assert_eq!(prof.status, 200);
        assert_eq!(prof.text(), "sid=abc123");

        let mut blocked_spec = RequestSpec::get(format!("{base}/redir-evil"));
        blocked_spec.follow_redirects = true;
        let err = h.send(blocked_spec).await.unwrap_err();
        assert!(matches!(err, HarnessError::BadSpec(_)));

        let log = h.request_log(None).await;
        assert!(!log.is_empty());
        assert!(log[0].request_body_sha.is_some());
        assert!(log[0].response_sha.is_some());
    }
}
