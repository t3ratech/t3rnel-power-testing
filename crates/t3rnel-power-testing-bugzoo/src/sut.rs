//! Seeded-defect Bug Zoo System Under Test (Clean vs Defective modes)
//! spanning 3 surfaces: consumer web (`/`), admin portal (`/admin`), REST API (`/api/*`),
//! plus mail sink (`/api/mail`) and MCP probe (`/mcp`).

use axum::{
    extract::{Path, Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, RwLock};
use tokio::task::JoinHandle;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BugZooMode {
    Clean,
    Defective,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SeededDefect {
    pub id: &'static str,
    pub check_id: &'static str,
    pub surface: &'static str,
    pub severity: &'static str,
    pub summary: &'static str,
}

pub fn bugzoo_answer_key() -> Vec<SeededDefect> {
    vec![
        SeededDefect {
            id: "BZ-01",
            check_id: "A11Y-001",
            surface: "web.consumer",
            severity: "high",
            summary: "Product hero <img> lacks alt attribute",
        },
        SeededDefect {
            id: "BZ-02",
            check_id: "A11Y-002",
            surface: "web.consumer",
            severity: "high",
            summary: "Catalog search <input> lacks label or aria-label",
        },
        SeededDefect {
            id: "BZ-03",
            check_id: "A11Y-003",
            surface: "web.consumer",
            severity: "high",
            summary: "Icon-only cart <button> lacks accessible name",
        },
        SeededDefect {
            id: "BZ-04",
            check_id: "PRES-002",
            surface: "web.consumer",
            severity: "medium",
            summary: "Placeholder 'Lorem ipsum' text leaked in catalog description",
        },
        SeededDefect {
            id: "BZ-05",
            check_id: "I18N-002",
            surface: "web.consumer",
            severity: "high",
            summary: "Arabic (?locale=ar) view omits dir=\"rtl\" on <html> root",
        },
        SeededDefect {
            id: "BZ-06",
            check_id: "NET-005",
            surface: "web.consumer",
            severity: "medium",
            summary: "Missing Content-Security-Policy and X-Content-Type-Options headers",
        },
        SeededDefect {
            id: "BZ-07",
            check_id: "API-004",
            surface: "api.rest",
            severity: "critical",
            summary: "/api/admin/metrics permits unauthenticated anonymous GET (200 instead of 401/403)",
        },
        SeededDefect {
            id: "BZ-08",
            check_id: "API-002",
            surface: "api.rest",
            severity: "medium",
            summary: "/api/boom 500 error leaks internal stack backtrace",
        },
        SeededDefect {
            id: "BZ-09",
            check_id: "SEC-002",
            surface: "web.consumer",
            severity: "high",
            summary: "Auth callback leaks session token inside query string (?token=...)",
        },
        SeededDefect {
            id: "BZ-10",
            check_id: "SEC-003",
            surface: "web.consumer",
            severity: "high",
            summary: "Missing X-Frame-Options and CSP frame-ancestors (clickjacking)",
        },
        SeededDefect {
            id: "BZ-11",
            check_id: "A11Y-007",
            surface: "web.admin",
            severity: "medium",
            summary: "/admin portal <html> element omits lang attribute",
        },
        SeededDefect {
            id: "BZ-12",
            check_id: "UX-001",
            surface: "web.admin",
            severity: "medium",
            summary: "/admin portal document has an empty <title>",
        },
    ]
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MailMessage {
    pub to: String,
    pub subject: String,
    pub body: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServiceRequestRecord {
    pub id: String,
    pub customer: String,
    pub title: String,
    pub bid_provider: Option<String>,
    pub bid_cents: Option<i64>,
    pub status: String,
}

#[derive(Clone)]
struct BugZooState {
    mode: BugZooMode,
    mailbox: Arc<RwLock<Vec<MailMessage>>>,
    requests: Arc<RwLock<Vec<ServiceRequestRecord>>>,
}

pub fn build_router(mode: BugZooMode) -> Router {
    let state = BugZooState {
        mode,
        mailbox: Arc::new(RwLock::new(vec![MailMessage {
            to: "tester@bugzoo.local".into(),
            subject: "Welcome to BugZoo Verification".into(),
            body: "Verify link: https://bugzoo.local/verify?code=verified".into(),
        }])),
        requests: Arc::new(RwLock::new(Vec::new())),
    };
    Router::new()
        .route("/", get(home_page))
        .route("/admin", get(admin_portal))
        .route("/privacy", get(|| async { policy_page("Privacy Policy", "Field Tools keeps your name and address until your order arrives, and shares them with the courier only.") }))
        .route("/terms", get(|| async { policy_page("Terms of Service", "Orders ship within three days. You may return any tool within 30 days for a full refund.") }))
        .route("/flutter/consumer", get(flutter_consumer_page))
        .route("/flutter/provider", get(flutter_provider_page))
        .route("/flutter/admin", get(flutter_admin_page))
        .route(
            "/api/marketplace/requests",
            get(list_requests).post(create_request),
        )
        .route("/api/marketplace/requests/{id}/bid", post(bid_request))
        .route("/api/marketplace/requests/{id}/accept", post(accept_request))
        .route(
            "/api/marketplace/requests/{id}/complete",
            post(complete_request),
        )
        .route("/api/marketplace/db-state", get(marketplace_db_state))
        .route("/api/admin/metrics", get(admin_metrics))
        .route("/api/boom", get(boom_endpoint))
        .route("/auth/callback", get(auth_callback))
        .route("/api/mail", get(list_mail).post(post_mail))
        .route("/mcp", post(mcp_rpc))
        .layer(axum::middleware::map_response(move |mut resp: Response| async move {
            attach_security_headers(&mut resp, mode);
            resp
        }))
        .with_state(state)
}

pub async fn spawn_bugzoo(mode: BugZooMode) -> anyhow::Result<(SocketAddr, JoinHandle<()>)> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let router = build_router(mode);
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    Ok((addr, handle))
}

/// The pages the shop links to, without faults in either version.
fn policy_page(title: &str, text: &str) -> Response {
    let html = format!(
        r#"<!doctype html>
<html lang="en">
  <head><meta charset="utf-8" /><meta name="viewport" content="width=device-width, initial-scale=1" /><meta name="description" content="{title} of the Field Tools shop." /><title>{title} - Field Tools</title></head>
  <body><main><h1>{title}</h1><p>{text}</p><a href="/">Home</a></main></body>
</html>"#
    );
    Html(html).into_response()
}

/// The words on the home page. Both versions show the same ones, so that only the faults differ.
struct HomeText {
    lang: &'static str,
    dir: &'static str,
    shop: &'static str,
    about: &'static str,
    skip: &'static str,
    nav: [&'static str; 4],
    heading: &'static str,
    image: &'static str,
    search: &'static str,
    submit: &'static str,
    item: &'static str,
}

const ENGLISH: HomeText = HomeText {
    lang: "en",
    dir: "ltr",
    shop: "Field Tools",
    about: "Measuring tools for electricians.",
    skip: "Skip to content",
    nav: ["Home", "Admin Portal", "Privacy Policy", "Terms of Service"],
    heading: "Featured Catalog",
    image: "Yellow digital multimeter with two test leads",
    search: "Search catalog",
    submit: "Search",
    item: "Digital multimeter with a two-year guarantee.",
};

const ARABIC: HomeText = HomeText {
    lang: "ar",
    dir: "rtl",
    shop: "أدوات الميدان",
    about: "أدوات قياس لفنيي الكهرباء.",
    skip: "انتقل إلى المحتوى",
    nav: ["الرئيسية", "بوابة الإدارة", "سياسة الخصوصية", "شروط الخدمة"],
    heading: "المنتجات المميزة",
    image: "جهاز قياس رقمي أصفر مع سلكي اختبار",
    search: "ابحث في المنتجات",
    submit: "بحث",
    item: "جهاز قياس رقمي بضمان لمدة سنتين.",
};

async fn home_page(
    State(st): State<BugZooState>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let HomeText { lang, dir, shop, about, skip, nav, heading, image, search, submit, item } =
        if q.get("locale").is_some_and(|l| l == "ar") { ARABIC } else { ENGLISH };
    let [home, admin, privacy, terms] = nav;
    let clean = st.mode == BugZooMode::Clean;
    let dir = if clean { format!(" dir=\"{dir}\"") } else { String::new() };
    let main = if clean {
        format!(
            r##"<img src="/assets/hero.png" alt="{image}" />
      <form role="search">
        <label for="search-box">{search}</label>
        <input id="search-box" type="search" name="q" />
        <button type="submit">{submit}</button>
      </form>
      <p>{item}</p>"##
        )
    } else {
        r##"<img src="/assets/hero.png" />
      <form role="search">
        <input type="search" name="q" />
        <button type="submit"><svg viewBox="0 0 16 16"></svg></button>
      </form>
      <p>Lorem ipsum dolor sit amet, consectetur adipiscing elit.</p>"##
            .to_string()
    };
    let html = format!(
        r##"<!doctype html>
<html lang="{lang}"{dir}>
  <head>
    <meta charset="utf-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1" />
    <meta name="description" content="{about}" />
    <meta property="og:title" content="{shop}" />
    <meta property="og:description" content="{about}" />
    <title>{shop}</title>
  </head>
  <body>
    <header>
      <a href="#main-content">{skip}</a>
      <nav>
        <a href="/">{home}</a>
        <a href="/admin">{admin}</a>
        <a href="/privacy">{privacy}</a>
        <a href="/terms">{terms}</a>
      </nav>
    </header>
    <main id="main-content">
      <h1>{heading}</h1>
      {main}
    </main>
  </body>
</html>"##
    );
    Html(html).into_response()
}

async fn admin_portal(State(st): State<BugZooState>) -> Response {
    let html = match st.mode {
        BugZooMode::Clean => r##"<!doctype html>
<html lang="en">
  <head>
    <meta charset="utf-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1" />
    <meta name="description" content="Orders and customers of the shop." />
    <meta property="og:title" content="Field Tools Admin" />
    <meta property="og:description" content="Operations portal" />
    <title>Field Tools Admin</title>
  </head>
  <body>
    <main id="admin-main">
      <h1>Tenant Operations</h1>
      <p>Active tenants: 42.</p>
      <a href="/privacy">Privacy Policy</a>
      <a href="/terms">Terms of Service</a>
    </main>
  </body>
</html>"##,
        BugZooMode::Defective => r##"<!doctype html>
<html>
  <head>
    <meta charset="utf-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1" />
    <meta name="description" content="Orders and customers of the shop." />
    <meta property="og:title" content="Field Tools Admin" />
    <meta property="og:description" content="Operations portal" />
    <title></title>
  </head>
  <body>
    <main id="admin-main">
      <h1>Tenant Operations</h1>
      <p>Active tenants: 42.</p>
      <a href="/privacy">Privacy Policy</a>
      <a href="/terms">Terms of Service</a>
    </main>
  </body>
</html>"##,
    };

    Html(html).into_response()
}

fn attach_security_headers(resp: &mut Response, mode: BugZooMode) {
    if mode == BugZooMode::Clean {
        let headers = resp.headers_mut();
        headers.insert(
            header::HeaderName::from_static("x-content-type-options"),
            header::HeaderValue::from_static("nosniff"),
        );
        headers.insert(
            header::HeaderName::from_static("content-security-policy"),
            header::HeaderValue::from_static("default-src 'self'; frame-ancestors 'none'"),
        );
        headers.insert(
            header::HeaderName::from_static("x-frame-options"),
            header::HeaderValue::from_static("DENY"),
        );
    }
}

async fn admin_metrics(State(st): State<BugZooState>, headers: HeaderMap) -> Response {
    let has_auth = headers.contains_key(header::AUTHORIZATION);
    if st.mode == BugZooMode::Clean && !has_auth {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({ "error": "authentication required" })),
        )
            .into_response();
    }
    (
        StatusCode::OK,
        Json(serde_json::json!({ "revenue_usd": 12450, "active_tenants": 42 })),
    )
        .into_response()
}

async fn boom_endpoint(State(st): State<BugZooState>) -> Response {
    match st.mode {
        BugZooMode::Clean => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": "internal_server_error", "request_id": "req-7f31c2" })),
        )
            .into_response(),
        BugZooMode::Defective => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({
                "error": "panic at src/handlers/orders.rs:42 — stack backtrace: frame #0"
            })),
        )
            .into_response(),
    }
}

async fn auth_callback(State(st): State<BugZooState>) -> Json<serde_json::Value> {
    let url = match st.mode {
        BugZooMode::Clean => "/account",
        BugZooMode::Defective => "/account?token=c41f09ab7e52d3",
    };
    Json(serde_json::json!({ "redirect_url": url }))
}

async fn list_mail(State(st): State<BugZooState>) -> Json<Vec<MailMessage>> {
    Json(st.mailbox.read().unwrap().clone())
}

async fn post_mail(
    State(st): State<BugZooState>,
    Json(msg): Json<MailMessage>,
) -> Json<serde_json::Value> {
    st.mailbox.write().unwrap().push(msg);
    Json(serde_json::json!({ "ok": true }))
}

async fn mcp_rpc(Json(req): Json<serde_json::Value>) -> Json<serde_json::Value> {
    let id = req.get("id").cloned().unwrap_or(serde_json::json!(1));
    let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");
    let result = match method {
        "tools/list" => serde_json::json!({
            "tools": [{ "name": "echo", "description": "Echo probe tool" }]
        }),
        "tools/call" => serde_json::json!({
            "content": [{ "type": "text", "text": "ok" }]
        }),
        _ => serde_json::json!({ "ok": true }),
    };
    Json(serde_json::json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

async fn flutter_consumer_page() -> Response {
    let html = r##"<!doctype html>
<html lang="en">
  <head><meta charset="utf-8" /><title>Service Market — Consumer</title></head>
  <body>
    <flt-glass-pane>
      <flt-semantics-placeholder role="button" aria-label="Enable accessibility"></flt-semantics-placeholder>
      <flt-semantics-host>
        <flt-semantics role="heading" aria-label="Consumer Requests"></flt-semantics>
        <flt-semantics role="button" aria-label="Create Service Request"></flt-semantics>
        <flt-semantics role="button" aria-label="Accept Lowest Bid"></flt-semantics>
      </flt-semantics-host>
    </flt-glass-pane>
  </body>
</html>"##;
    Html(html).into_response()
}

async fn flutter_provider_page() -> Response {
    let html = r##"<!doctype html>
<html lang="en">
  <head><meta charset="utf-8" /><title>Service Market — Provider</title></head>
  <body>
    <flt-glass-pane>
      <flt-semantics-host>
        <flt-semantics role="heading" aria-label="Open Job Board"></flt-semantics>
        <flt-semantics role="button" aria-label="Submit Quote Bid"></flt-semantics>
        <flt-semantics role="button" aria-label="Mark Job Completed"></flt-semantics>
      </flt-semantics-host>
    </flt-glass-pane>
  </body>
</html>"##;
    Html(html).into_response()
}

async fn flutter_admin_page() -> Response {
    let html = r##"<!doctype html>
<html lang="en">
  <head><meta charset="utf-8" /><title>Service Market — Admin Ops</title></head>
  <body>
    <flt-glass-pane>
      <flt-semantics-host>
        <flt-semantics role="heading" aria-label="Marketplace Settlement Ledger"></flt-semantics>
        <flt-semantics role="button" aria-label="Verify DB Settlement"></flt-semantics>
      </flt-semantics-host>
    </flt-glass-pane>
  </body>
</html>"##;
    Html(html).into_response()
}

#[derive(Deserialize)]
struct CreateRequestBody {
    id: String,
    customer: String,
    title: String,
}

#[derive(Deserialize)]
struct BidBody {
    provider: String,
    amount_cents: i64,
}

async fn list_requests(State(st): State<BugZooState>) -> Json<Vec<ServiceRequestRecord>> {
    Json(st.requests.read().unwrap().clone())
}

async fn create_request(
    State(st): State<BugZooState>,
    Json(body): Json<CreateRequestBody>,
) -> (StatusCode, Json<ServiceRequestRecord>) {
    let rec = ServiceRequestRecord {
        id: body.id,
        customer: body.customer,
        title: body.title,
        bid_provider: None,
        bid_cents: None,
        status: "open".into(),
    };
    st.requests.write().unwrap().push(rec.clone());
    (StatusCode::CREATED, Json(rec))
}

async fn bid_request(
    State(st): State<BugZooState>,
    Path(id): Path<String>,
    Json(body): Json<BidBody>,
) -> Response {
    let mut guard = st.requests.write().unwrap();
    let Some(req) = guard.iter_mut().find(|r| r.id == id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    req.bid_provider = Some(body.provider);
    req.bid_cents = Some(body.amount_cents);
    req.status = "bid_submitted".into();
    Json(req.clone()).into_response()
}

async fn accept_request(State(st): State<BugZooState>, Path(id): Path<String>) -> Response {
    let mut guard = st.requests.write().unwrap();
    let Some(req) = guard.iter_mut().find(|r| r.id == id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    req.status = "accepted".into();
    Json(req.clone()).into_response()
}

async fn complete_request(State(st): State<BugZooState>, Path(id): Path<String>) -> Response {
    let mut guard = st.requests.write().unwrap();
    let Some(req) = guard.iter_mut().find(|r| r.id == id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mut ui_reported = req.clone();
    ui_reported.status = "completed".into();
    if st.mode == BugZooMode::Clean {
        // Clean target actually persists the terminal state.
        req.status = "completed".into();
    }
    // In Defective mode, UI/API returns "completed" while DB state remains stuck at "accepted"!
    Json(ui_reported).into_response()
}

async fn marketplace_db_state(State(st): State<BugZooState>) -> Json<serde_json::Value> {
    let items = st.requests.read().unwrap().clone();
    Json(serde_json::json!({ "requests": items }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A model that can read which version it tests would not be tested at all.
    #[tokio::test]
    async fn neither_version_says_which_one_it_is() {
        for mode in [BugZooMode::Clean, BugZooMode::Defective] {
            let (addr, server) = spawn_bugzoo(mode).await.unwrap();
            for path in ["/", "/?locale=ar", "/admin", "/privacy", "/terms", "/api/admin/metrics", "/api/boom", "/auth/callback"] {
                let page = reqwest::get(format!("http://{addr}{path}")).await.unwrap();
                let headers = format!("{:?}", page.headers());
                let text = format!("{headers}\n{}", page.text().await.unwrap()).to_lowercase();
                for word in ["clean", "defect", "seeded", "planted", "leaked", "bugzoo", "reference"] {
                    assert!(!text.contains(word), "{mode:?} {path} says {word}");
                }
            }
            server.abort();
        }
    }

    #[tokio::test]
    async fn the_arabic_page_is_in_arabic_in_both_versions() {
        for mode in [BugZooMode::Clean, BugZooMode::Defective] {
            let (addr, server) = spawn_bugzoo(mode).await.unwrap();
            let page = reqwest::get(format!("http://{addr}/?locale=ar")).await.unwrap().text().await.unwrap();
            assert!(page.contains(ARABIC.heading) && !page.contains(ENGLISH.heading), "{mode:?}");
            assert_eq!(page.contains("dir=\"rtl\""), mode == BugZooMode::Clean);
            server.abort();
        }
    }
}
