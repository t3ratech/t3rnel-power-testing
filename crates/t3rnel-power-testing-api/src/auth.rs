//! Authentication, RBAC (operator vs viewer), Host/Origin checks, CORS, and security headers.

use crate::state::ApiState;
use axum::{
    body::Body,
    extract::State,
    http::{header, HeaderMap, HeaderName, HeaderValue, Method, Request, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
    Json,
};
use serde_json::json;
use std::sync::atomic::Ordering;
use t3rnel_power_testing_core::{constant_time_eq, is_loopback_bind, EngineConfig};
use t3rnel_power_testing_gateway::normalize_target_host;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Operator,
    Viewer,
}

impl Role {
    pub fn can_mutate(self) -> bool {
        matches!(self, Role::Operator)
    }
}

/// Validates security preconditions before binding a network socket.
pub fn validate_startup_security(cfg: &EngineConfig) -> Result<(), String> {
    let has_token = cfg
        .api_token
        .as_deref()
        .map(str::trim)
        .is_some_and(|s| !s.is_empty());
    if !is_loopback_bind(&cfg.bind) && !has_token {
        return Err(format!(
            "refusing to bind non-loopback address '{}' without T3PT_API_TOKEN configured",
            cfg.bind
        ));
    }
    Ok(())
}

/// Axum middleware enforcing Host validation, Origin/CORS policy, Bearer RBAC, and security headers.
pub async fn security_middleware(
    State(state): State<ApiState>,
    mut req: Request<Body>,
    next: Next,
) -> Response {
    state.metrics.requests_total.fetch_add(1, Ordering::Relaxed);
    let request_id = Uuid::now_v7().to_string();
    let cfg = state.config.read().await.clone();
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let headers = req.headers();

    if !host_is_allowed(headers, &cfg) {
        state.metrics.requests_forbidden.fetch_add(1, Ordering::Relaxed);
        return finalize_response(
            reject(StatusCode::FORBIDDEN, "host header not allowed"),
            None,
            &request_id,
        );
    }

    let origin = headers
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from);

    if let Some(ref orig) = origin {
        if !is_same_origin(orig, headers) && !origin_is_allowed(orig, &cfg) {
            state.metrics.requests_forbidden.fetch_add(1, Ordering::Relaxed);
            return finalize_response(
                reject(StatusCode::FORBIDDEN, "origin not allowed"),
                None,
                &request_id,
            );
        }
    }

    if method == Method::OPTIONS {
        let mut resp = StatusCode::NO_CONTENT.into_response();
        apply_preflight_headers(&mut resp);
        return finalize_response(resp, origin.as_deref(), &request_id);
    }

    if requires_auth(&path) {
        let role = match authenticate_request(headers, &cfg, &state) {
            Ok(r) => r,
            Err(status) => {
                state
                    .metrics
                    .requests_auth_denied
                    .fetch_add(1, Ordering::Relaxed);
                let msg = if status == StatusCode::UNAUTHORIZED {
                    "bearer authentication required"
                } else {
                    "insufficient permissions"
                };
                return finalize_response(reject(status, msg), origin.as_deref(), &request_id);
            }
        };
        if !is_read_only_method(&method) && !role.can_mutate() && !is_rpc_endpoint(&path) {
            state.metrics.requests_forbidden.fetch_add(1, Ordering::Relaxed);
            return finalize_response(
                reject(StatusCode::FORBIDDEN, "viewer token cannot perform mutating actions"),
                origin.as_deref(),
                &request_id,
            );
        }
        req.extensions_mut().insert(role);
    }

    let resp = next.run(req).await;
    if resp.status().is_server_error() {
        state
            .metrics
            .requests_server_error
            .fetch_add(1, Ordering::Relaxed);
    }
    finalize_response(resp, origin.as_deref(), &request_id)
}

fn is_rpc_endpoint(path: &str) -> bool {
    matches!(path, "/mcp" | "/api/v1/mcp" | "/api/v1/codemode/exec")
}

fn requires_auth(path: &str) -> bool {
    if matches!(
        path,
        "/api/v1/health" | "/api/v1/version" | "/api/v1/openapi.json" | "/health" | "/version"
    ) {
        return false;
    }
    path.starts_with("/api/") || path == "/mcp" || path.starts_with("/mcp/")
}

fn is_read_only_method(method: &Method) -> bool {
    matches!(*method, Method::GET | Method::HEAD)
}

fn authenticate_request(
    headers: &HeaderMap,
    cfg: &EngineConfig,
    state: &ApiState,
) -> Result<Role, StatusCode> {
    if let Some(presented) = extract_bearer(headers) {
        if constant_time_eq(presented.as_bytes(), state.operator_token.as_bytes()) {
            return Ok(Role::Operator);
        }
        if let Some(ref viewer) = state.viewer_token {
            if constant_time_eq(presented.as_bytes(), viewer.as_bytes()) {
                return Ok(Role::Viewer);
            }
        }
        return Err(StatusCode::UNAUTHORIZED);
    }

    let has_configured_token = cfg
        .api_token
        .as_deref()
        .map(str::trim)
        .is_some_and(|s| !s.is_empty());
    if !has_configured_token && cfg.local_only && is_loopback_bind(&cfg.bind) {
        return Ok(Role::Operator);
    }
    Err(StatusCode::UNAUTHORIZED)
}

fn extract_bearer(headers: &HeaderMap) -> Option<&str> {
    let raw = headers.get(header::AUTHORIZATION)?.to_str().ok()?.trim();
    let rest = raw
        .strip_prefix("Bearer ")
        .or_else(|| raw.strip_prefix("bearer "))?
        .trim();
    if rest.is_empty() {
        None
    } else {
        Some(rest)
    }
}

pub fn host_is_allowed(headers: &HeaderMap, cfg: &EngineConfig) -> bool {
    let Some(raw_host) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) else {
        return true;
    };
    let host = strip_port_from_host(raw_host);
    if matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1") {
        return true;
    }
    let bind_host = strip_port_from_host(&cfg.bind);
    if !bind_host.is_empty() && bind_host != "0.0.0.0" && bind_host != "::" && host == bind_host {
        return true;
    }
    cfg.allowed_hosts
        .iter()
        .filter_map(|h| normalize_target_host(h))
        .any(|allowed| allowed == host)
}

/// The console calling the server it was loaded from, whatever the port. `host_is_allowed` has vetted the
/// Host header by now, so a name that merely points at this machine does not get here.
fn is_same_origin(origin: &str, headers: &HeaderMap) -> bool {
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok()).map(str::trim);
    let from = origin.strip_prefix("http://").or_else(|| origin.strip_prefix("https://"));
    matches!((from, host), (Some(from), Some(host)) if from.eq_ignore_ascii_case(host))
}

pub fn origin_is_allowed(origin: &str, cfg: &EngineConfig) -> bool {
    let norm = origin.trim().trim_end_matches('/').to_ascii_lowercase();
    cfg.allowed_origins
        .iter()
        .map(|o| o.trim().trim_end_matches('/').to_ascii_lowercase())
        .any(|allowed| allowed == norm)
}

fn strip_port_from_host(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix('[') {
        return rest
            .split(']')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
    }
    match trimmed.rsplit_once(':') {
        Some((h, port)) if !h.contains(':') && port.chars().all(|c| c.is_ascii_digit()) => {
            h.trim().to_ascii_lowercase()
        }
        _ => trimmed.to_ascii_lowercase(),
    }
}

fn reject(status: StatusCode, msg: &str) -> Response {
    (
        status,
        Json(json!({
            "error": msg,
            "status": status.as_u16(),
        })),
    )
        .into_response()
}

fn apply_preflight_headers(resp: &mut Response) {
    let hdrs = resp.headers_mut();
    hdrs.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("GET, POST, PUT, PATCH, DELETE, OPTIONS"),
    );
    hdrs.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static("Authorization, Content-Type"),
    );
    hdrs.insert(
        header::ACCESS_CONTROL_MAX_AGE,
        HeaderValue::from_static("600"),
    );
}

fn finalize_response(mut resp: Response, allowed_origin: Option<&str>, request_id: &str) -> Response {
    let hdrs = resp.headers_mut();
    hdrs.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    hdrs.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    hdrs.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    hdrs.entry(header::CONTENT_SECURITY_POLICY).or_insert_with(|| {
        HeaderValue::from_static(
            "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; connect-src 'self'; frame-ancestors 'none'",
        )
    });
    if let Ok(rid_val) = HeaderValue::from_str(request_id) {
        hdrs.insert(HeaderName::from_static("x-request-id"), rid_val);
    }
    if let Some(orig) = allowed_origin {
        if let Ok(orig_val) = HeaderValue::from_str(orig) {
            hdrs.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, orig_val);
            hdrs.insert(header::VARY, HeaderValue::from_static("Origin"));
        }
    }
    resp
}
