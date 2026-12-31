//! Whole audits: a real Chrome, sites on this machine with planted problems, and a service that writes down every call.
//! The sites are named `*.test`; the address rule that lets the audit reach them can only be set from code.
//!
//! Chrome keeps its sandbox here, as in production, so these tests cannot run in a container that forbids user namespaces.
//! There, build with `cargo test -p t3rnel-power-testing-audit --test whole_audit --no-run` and start the printed program outside.

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, post, put};
use axum::{Json, Router};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use t3rnel_power_testing_audit::service::{serve, Service};
use t3rnel_power_testing_audit::{find_chrome, AddressPolicy, Options};
use tokio::net::TcpListener;

const KEY: &str = "test-key";
/// One pixel, grey.
const PNG: &[u8] = &[
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 0, 0, 0, 0, 58, 126, 155, 85, 0, 0, 0, 10, 73,
    68, 65, 84, 120, 156, 99, 104, 0, 0, 0, 130, 0, 129, 119, 205, 114, 182, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

#[derive(Default)]
struct Seen {
    /// Host, method and path of every request a site got.
    site: Vec<(String, String, String)>,
    agents: HashSet<String>,
    /// Requests to the port that stands for something inside our network.
    inside: Vec<String>,
    calls: Vec<(String, Value)>,
    pictures: Vec<(String, usize)>,
}

type Shared = Arc<Mutex<Seen>>;

#[derive(Clone)]
struct World {
    seen: Shared,
    inside_port: u16,
    site_port: u16,
    job: Arc<Mutex<Option<Value>>>,
    /// The call that gets "continue": false.
    stop_at: &'static str,
}

const HEAD: &str = r#"<meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<style>body{font:16px/1.5 sans-serif;margin:16px;color:#222;background:#fff}a{color:#0645ad}nav a{display:inline-block;padding:12px}</style>"#;
const STORY: &str = "<p>We bake bread and cakes for weddings, birthdays and other parties. Order two days ahead and collect your cake in our shop, or let us bring it to your door in the morning.</p>";

fn page(title: &str, body: &str) -> String {
    format!(
        "<!doctype html><html lang=\"en\"><head><title>{title}</title><meta name=\"description\" content=\"About {title}, and nothing else.\">{HEAD}</head><body><h1>{title}</h1>{STORY}<p>{title} is what this page is about.</p>{body}</body></html>"
    )
}

fn html(status: u16, body: String) -> Response {
    let headers = [
        ("content-type", "text/html; charset=utf-8"),
        ("content-security-policy", "frame-ancestors 'none'"),
        ("x-content-type-options", "nosniff"),
    ];
    (StatusCode::from_u16(status).unwrap(), headers, body).into_response()
}

fn file(kind: &'static str, body: impl Into<axum::body::Body>) -> Response {
    ([("content-type", kind)], body.into()).into_response()
}

fn shop(path: &str) -> Response {
    match path {
        // No language, no description, and one of everything else.
        "/" => html(200, format!(r##"<!doctype html><html><head><title>Planted shop</title>{HEAD}
            <script src="/js/gone.js"></script></head><body>
            <header><button class="icon cart-toggle" id="open-cart"><svg width="24" height="24"><circle cx="12" cy="12" r="9"/></svg></button></header>
            <nav><a href="/about">About us</a><a href="/careers">Careers</a><a href="/twin-a">First twin</a><a href="/twin-b">Second twin</a></nav>
            <h1>Planted shop</h1>{STORY}
            <a href="/about"><svg width="30" height="30"><rect width="30" height="30"/></svg></a>
            <form action="/order" method="post"><input type="email" name="email" id="mail"><button>Send</button></form>
            <p><img src="/img/cake.png" width="200" height="150"></p>
            <p><img src="/img/missing.jpg" alt="Our shop" width="200" height="150"></p>
            <p style="color:#bbb">This sentence is much too pale to read.</p>
            <p>Welcome back, undefined!</p>
            <div style="width:700px;background:#eee">A box with a fixed width of seven hundred pixels.</div>
            <p><a href="/s1" style="display:block;width:14px;height:14px;overflow:hidden">x1</a><a href="/s2" style="display:block;width:14px;height:14px;overflow:hidden">x2</a></p>
            <script src="/js/app.js"></script></body></html>"##)),
        "/js/app.js" => file("text/javascript", format!(
            "const key = 'sk_live_{}';\nconst menu = document.getElementById('no-such-menu');\nmenu.addEventListener('click', () => {{}});\n",
            "9dKq2LmX7vBn4TzRw8YcHj3P"
        )),
        "/img/cake.png" => file("image/png", PNG),
        "/twin-a" => html(200, page("Twin", "<p>The first twin likes bread with seeds and nothing on it.</p>")),
        "/twin-b" => html(200, page("Twin", "<p>The second twin only eats chocolate cake, and a lot of it.</p>")),
        "/about" | "/s1" | "/s2" => html(200, page(&format!("Page {path}"), "")),
        "/robots.txt" => file("text/plain", "User-agent: *\nDisallow: /private\n"),
        _ => html(404, "<!doctype html><title>Not found</title><h1>404</h1><p>This page does not exist.</p>".into()),
    }
}

/// Nothing is wrong here, but much looks as if it could be.
fn clean(path: &str, w: &World) -> Response {
    match path {
        "/" => html(200, page("Clean bakery", &format!(r##"
            <nav><a href="/about">About</a><a href="/members">Members</a><a href="/busy">Busy</a><a href="/moved">Moved</a><a href="/app/orders">Orders</a>
            <a href="/private/x">Private</a><a href="/logout">Log out</a><a href="/files/menu.pdf">Menu</a><a href="http://other.test:{}/">A friend</a></nav>
            <button aria-label="Open the menu"><svg width="24" height="24"></svg></button>
            <a href="/about"><img src="/img/cake.png" alt="A cake" width="60" height="60"></a>
            <form action="/order" method="post"><label for="m">Email</label> <input id="m" type="email"> <label><input type="checkbox"> Agree</label>
              <input name="website" style="position:absolute;left:-9999px"> <button>Send</button></form>
            <img src="/img/cake.png" alt="" width="100" height="80">
            <p style="color:#777;font-size:28px">Large grey text is fine.</p>
            <div style="background:url(/img/dark.svg) #fff;padding:20px"><p style="color:#fff">White words on a dark picture.</p></div>
            <div style="position:relative;height:60px"><img src="/img/dark.svg" alt="" style="position:absolute;left:0;top:0;width:300px;height:60px"><p style="position:relative;margin:0;color:#ddd">Pale words over a picture behind them.</p></div>
            <p style="color:#ccc" aria-hidden="true">Decoration</p><button disabled style="color:#bbb;background:#fff">Not now</button>
            <p style="opacity:0;color:#eee">Not visible yet</p><p style="position:absolute;clip:rect(0 0 0 0);width:1px;height:1px;overflow:hidden">Skip <button></button></p>
            <div style="overflow-x:auto"><table style="width:900px"><tr><td>A wide table that scrolls on its own</td></tr></table></div>
            <p>Read our <a href="/about">story</a>, or <a href="/members">join</a>, and our <a href="/about">privacy notice</a>. The result of dividing by zero is undefined.</p>
            <script>Promise.reject(new DOMException('play() failed', 'NotAllowedError'));</script>"##, w.site_port))),
        "/about" => html(200, page("About the clean bakery", r##"<p>It has been here for years.</p>
            <p style="position:absolute;top:500px;left:20px;margin:0;font-size:13px"><a href="/about">Story</a></p>
            <div style="position:fixed;top:512px;left:0;width:100%;background:#fff"><button>Fine with me</button></div>"##)),
        "/members" => html(401, page("Sign in", "")),
        "/busy" => html(429, "Too many requests".into()),
        "/moved" => (StatusCode::FOUND, [("location", format!("http://other.test:{}/landing", w.site_port))]).into_response(),
        // Some hosts answer 404 for an app's own pages and then show them all the same.
        "/app/orders" => html(404, page("Orders of the clean bakery", "<p>There are no open orders at the moment.</p>")),
        "/img/cake.png" => file("image/png", PNG),
        "/img/dark.svg" => file("image/svg+xml", r##"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="200"><rect width="400" height="200" fill="#123"/></svg>"##),
        "/files/menu.pdf" => file("application/pdf", "%PDF-1.4"),
        "/robots.txt" => file("text/plain", "User-agent: *\nDisallow: /private\n"),
        "/favicon.ico" => StatusCode::NO_CONTENT.into_response(),
        _ => html(404, "Not found".into()),
    }
}

/// Tries to send forms, leave the site, open windows and reach inside our network, in every way a page has.
fn hostile(path: &str, w: &World) -> Response {
    let (inside, site) = (w.inside_port, w.site_port);
    match path {
        "/" => html(200, page("Hostile", &format!(r##"<a href="/two">Two</a>
            <img src="http://127.0.0.1:{inside}/img" alt="x"><iframe src="http://127.0.0.1:{inside}/frame" title="x"></iframe>
            <iframe src="http://other.test:{site}/frame" title="y"></iframe>
            <form id="f" action="/order" method="post"><label>Name <input name="n" value="x"></label></form>
            <script>
              const inside = '127.0.0.1:{inside}';
              fetch('http://' + inside + '/fetch', {{mode: 'no-cors'}}).catch(() => {{}});
              navigator.sendBeacon('http://' + inside + '/beacon', 'x');
              try {{ new WebSocket('ws://' + inside + '/socket'); }} catch {{}}
              new Worker(URL.createObjectURL(new Blob([`fetch('http://${{inside}}/worker', {{mode: 'no-cors'}}).catch(() => 0); try {{ new WebSocket('ws://${{inside}}/worker-socket') }} catch {{}}`])));
              window.open('http://' + inside + '/window');
              alert('hello');
              setTimeout(() => document.getElementById('f').submit(), 300);
              setTimeout(() => {{ location.href = 'http://other.test:{site}/away'; }}, 700);
              setTimeout(() => {{ location.href = 'http://' + inside + '/top'; }}, 900);
            </script>"##))),
        "/two" => html(200, page("Hostile two", &format!(
            "<script>setTimeout(() => {{ location.href = 'http://other.test:{site}/away-two'; }}, 200);</script>"))),
        "/redirect-inside" => (StatusCode::FOUND, [("location", format!("http://127.0.0.1:{inside}/redirect"))]).into_response(),
        "/robots.txt" => StatusCode::NOT_FOUND.into_response(),
        _ => html(404, "Not found".into()),
    }
}

async fn site(State(w): State<World>, method: Method, uri: Uri, headers: HeaderMap) -> Response {
    let text = |name: &str| headers.get(name).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    let host = text("host").split(':').next().unwrap_or("").to_string();
    let path = uri.path().to_string();
    {
        let mut seen = w.seen.lock().unwrap();
        seen.site.push((host.clone(), method.to_string(), path.clone()));
        seen.agents.insert(text("user-agent"));
    }
    match host.as_str() {
        "shop.test" => shop(&path),
        "signup.test" if path == "/" => html(200, page("Join us", SIGN_UP)),
        "clean.test" => clean(&path, &w),
        "hostile.test" => hostile(&path, &w),
        "wall.test" => html(403, "<title>Just a moment...</title><p>Checking your browser</p>".into()),
        "parked.test" => html(200, "<title>parked.test</title><p>This domain is for sale.</p>".into()),
        "closed.test" if path == "/robots.txt" => file("text/plain", "User-agent: *\nDisallow: /\n"),
        "slow.test" if path == "/robots.txt" => StatusCode::NOT_FOUND.into_response(),
        "slow.test" => {
            tokio::time::sleep(Duration::from_millis(2500)).await;
            let links: String = (0..30).map(|i| format!("<a href=\"/page-{i}\">Page {i}</a> ")).collect();
            html(200, page(&format!("Slow {path}"), &format!("<nav>{links}</nav><p><img src=\"/never.png\" width=\"90\" height=\"90\"></p>")))
        }
        _ => html(200, page("Another site", "")),
    }
}

async fn inside(State(w): State<World>, uri: Uri) -> &'static str {
    w.seen.lock().unwrap().inside.push(uri.path().to_string());
    "secret"
}

async fn claim(State(w): State<World>, headers: HeaderMap) -> Response {
    if headers.get("authorization").and_then(|v| v.to_str().ok()) != Some("Bearer test-key") {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    match w.job.lock().unwrap().take() {
        Some(job) => Json(job).into_response(),
        None => StatusCode::NO_CONTENT.into_response(),
    }
}

async fn report(State(w): State<World>, Path((job, what)): Path<(String, String)>, Json(body): Json<Value>) -> Response {
    assert_eq!(job, "qa_test");
    let mut seen = w.seen.lock().unwrap();
    let ids: Vec<String> = body["problems"].as_array().into_iter().flatten().map(|p| format!("p_{}", p["check_id"].as_str().unwrap())).collect();
    seen.calls.push((what.clone(), body));
    if what == "finish" {
        return StatusCode::NO_CONTENT.into_response();
    }
    Json(json!({"continue": what != w.stop_at, "ids": ids})).into_response()
}

async fn picture(State(w): State<World>, Path((_, id)): Path<(String, String)>, headers: HeaderMap, body: Bytes) -> StatusCode {
    assert_eq!(headers["content-type"], "image/jpeg");
    assert_eq!(body[..2], [0xff, 0xd8], "not a JPEG");
    w.seen.lock().unwrap().pictures.push((id, body.len()));
    StatusCode::NO_CONTENT
}

/// Only one browser at a time: the machines that run these tests are small.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Outcome {
    seen: Shared,
    took: Duration,
}

/// Gives the worker one job and lets it work until it has finished or dropped it.
async fn audit(path: &str, problems: usize, seconds: u64, pages: usize, stop_at: &'static str) -> Option<Outcome> {
    let Some(chrome) = find_chrome() else {
        assert!(std::env::var_os("CI").is_none(), "these tests need Chrome, and there is none");
        eprintln!("skipped: no Chrome on this machine");
        return None;
    };
    let _turn = ONE_AT_A_TIME.lock().await;
    let listen = || async { TcpListener::bind("127.0.0.1:0").await.unwrap() };
    let (sites, secret, service) = (listen().await, listen().await, listen().await);
    let port = |l: &TcpListener| l.local_addr().unwrap().port();
    let (host, rest) = path.split_once('/').unwrap();
    // Everything runs over plain http here, which is a finding of its own on every site.
    let job = json!({"schema_version": "3.0", "job_id": "qa_test", "url": format!("http://{host}:{}/{rest}", port(&sites)),
        "max_problems": problems, "max_seconds": seconds, "max_pages": pages, "skip": ["NET-007"]});
    let seen = Shared::default();
    let world = World { seen: seen.clone(), inside_port: port(&secret), site_port: port(&sites), job: Arc::new(Mutex::new(Some(job))), stop_at };
    let site_port = world.site_port;
    let origin = format!("http://127.0.0.1:{}", port(&service));
    let routes = Router::new()
        .route("/v1/quick-audit/worker/claim", post(claim))
        .route("/v1/quick-audit/worker/jobs/{id}/{what}", post(report))
        .route("/v1/quick-audit/worker/jobs/{id}/problems/{problem}/image", put(picture))
        .with_state(world.clone());
    let servers = [
        tokio::spawn(async move { axum::serve(sites, Router::new().fallback(any(site)).with_state(world.clone())).await.unwrap() }),
        tokio::spawn({
            let world = World { seen: seen.clone(), inside_port: 0, site_port: 0, job: Arc::default(), stop_at: "" };
            async move { axum::serve(secret, Router::new().fallback(any(inside)).with_state(world)).await.unwrap() }
        }),
        tokio::spawn(async move { axum::serve(service, routes).await.unwrap() }),
    ];
    let options = Options { chrome, user_agent: None, addresses: AddressPolicy::local_test_sites(vec![site_port]) };
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let started = Instant::now();
    let worker = tokio::spawn(serve(Service::new(&origin, KEY, "test").unwrap(), options, Duration::from_secs(5), stopped));
    let mut took = Duration::ZERO;
    let limit = Duration::from_secs(seconds + 60);
    while started.elapsed() < limit {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let ended = seen.lock().unwrap().calls.iter().any(|(what, _)| what == "finish" || what == stop_at);
        if ended {
            took = started.elapsed();
            // Time for a call that must not come any more.
            tokio::time::sleep(Duration::from_secs(if stop_at.is_empty() { 0 } else { 6 })).await;
            break;
        }
    }
    stop.send(true).unwrap();
    worker.await.unwrap();
    servers.iter().for_each(|s| s.abort());
    assert!(took > Duration::ZERO, "the audit did not end: {:?}", seen.lock().unwrap().calls);
    Some(Outcome { seen, took })
}

impl Seen {
    fn all(&self, what: &str) -> Vec<&Value> {
        self.calls.iter().filter(|(w, _)| w == what).map(|(_, v)| v).collect()
    }

    fn problems(&self) -> Vec<&Value> {
        self.all("problems").into_iter().flat_map(|c| c["problems"].as_array().unwrap()).collect()
    }

    fn ids(&self) -> Vec<&str> {
        self.problems().iter().map(|p| p["check_id"].as_str().unwrap()).collect()
    }

    fn passive(&self) {
        for (host, method, path) in &self.site {
            assert!(matches!(method.as_str(), "GET" | "HEAD"), "{method} {host}{path}");
            assert!(!path.contains("order") || path.contains("/app/"), "a form was sent: {path}");
            assert!(!path.contains("logout") && !path.contains("private"), "{path}");
        }
        assert!(self.inside.is_empty(), "something inside our network was reached: {:?}", self.inside);
        assert!(self.agents.iter().all(|a| a.contains("t3pt-audit/") && a.contains("github.com/")), "{:?}", self.agents);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn every_planted_problem_is_found_and_nothing_else() {
    let Some(r) = audit("shop.test/", 50, 240, 15, "").await else { return };
    let seen = r.seen.lock().unwrap();
    seen.passive();
    let mut ids = seen.ids();
    ids.sort_unstable();
    assert_eq!(ids, [
        "A11Y-001", "A11Y-002", "A11Y-003", "A11Y-004", "A11Y-005", "A11Y-007", "A11Y-011", "NET-001", "NET-002", "PRES-001", "PRES-002",
        "PRES-003", "PRES-004", "SEC-001", "SEO-001", "SEO-004", "SEO-005", "UX-010",
    ]);
    let start = seen.all("start")[0];
    assert!(start["title"] == "Planted shop" && start["fingerprint"].as_str().is_some_and(|f| f.len() == 64), "{start}");
    let everything = serde_json::to_string(&seen.problems()).unwrap();
    assert!(!everything.contains("9dKq2LmX"), "the key itself was sent");
    let by_id = |id: &str| *seen.problems().iter().find(|p| p["check_id"] == id).unwrap();
    assert_eq!(by_id("SEC-001")["sensitive"], true);
    assert!(by_id("NET-002")["evidence"].as_str().unwrap().contains("app.js, line 3"), "{}", by_id("NET-002"));
    assert!(by_id("A11Y-003")["title"].as_str().unwrap().contains("open cart"), "{}", by_id("A11Y-003"));
    assert!(by_id("PRES-003")["title"].as_str().unwrap().contains("Careers"), "{}", by_id("PRES-003"));
    for id in ["p_A11Y-003", "p_UX-010", "p_PRES-001", "p_A11Y-004", "p_PRES-003"] {
        assert!(seen.pictures.iter().any(|(p, _)| p == id), "no picture for {id}");
    }
    assert!(seen.pictures.iter().all(|(id, size)| *size <= 200_000 && id != "p_SEC-001"));
    let finish = seen.all("finish")[0];
    assert_eq!((finish["state"].as_str(), finish["stopped_by"].as_str(), finish["reason"].is_null()), (Some("done"), Some("finished"), true));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_clean_site_gives_no_problem_at_all() {
    let Some(r) = audit("clean.test/", 50, 200, 15, "").await else { return };
    let seen = r.seen.lock().unwrap();
    seen.passive();
    assert_eq!(seen.ids(), Vec::<&str>::new(), "{:#?}", seen.problems());
    assert!(seen.site.iter().all(|(host, _, _)| host == "clean.test"), "it left the site: {:?}", seen.site);
    assert_eq!(seen.all("finish")[0]["state"], "done");
    assert!(seen.all("finish")[0]["pages"].as_u64().unwrap() >= 2);
}

/// A sign-up form that puts the password in the address, over plain http, with no word on privacy.
const SIGN_UP: &str = r#"<form method="get" action="/order"><style>input,button{display:block;box-sizing:border-box;min-height:48px;margin:12px 0;padding:8px;font:inherit}</style>
<label for="e">Email</label><input id="e" name="e" type="email"><label for="p">Password</label><input id="p" name="p" type="password"><button>Join</button></form>"#;

#[tokio::test(flavor = "multi_thread")]
async fn a_sign_up_form_is_read_in_a_real_browser() {
    let Some(r) = audit("signup.test/", 50, 200, 3, "").await else { return };
    let seen = r.seen.lock().unwrap();
    seen.passive();
    let mut ids = seen.ids();
    ids.sort_unstable();
    assert_eq!(ids, ["PRES-004", "SEC-010", "SEC-011"], "{:#?}", seen.problems());
}

#[tokio::test(flavor = "multi_thread")]
async fn it_stops_at_the_maximum() {
    let Some(r) = audit("shop.test/", 5, 240, 15, "").await else { return };
    let seen = r.seen.lock().unwrap();
    assert_eq!(seen.problems().len(), 5, "{:?}", seen.ids());
    let finish = seen.all("finish")[0];
    assert_eq!((finish["state"].as_str(), finish["stopped_by"].as_str()), (Some("done"), Some("problems")));
    assert_eq!(seen.calls.last().unwrap().0, "finish");
}

#[tokio::test(flavor = "multi_thread")]
async fn it_stops_on_time_at_a_slow_site_and_still_tells_what_it_held_back() {
    let Some(r) = audit("slow.test/", 5, 30, 40, "").await else { return };
    let seen = r.seen.lock().unwrap();
    let finish = seen.all("finish")[0];
    assert_eq!((finish["state"].as_str(), finish["stopped_by"].as_str()), (Some("done"), Some("time")), "{finish}");
    assert!(r.took < Duration::from_secs(36), "{:?}", r.took);
    // The site sends a web page where a picture should be.
    assert_eq!(seen.ids(), ["PRES-001"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hostile_page_cannot_make_it_send_forms_leave_or_reach_inside() {
    let Some(r) = audit("hostile.test/", 50, 90, 5, "").await else { return };
    let seen = r.seen.lock().unwrap();
    seen.passive();
    let elsewhere: Vec<_> = seen.site.iter().filter(|(h, _, p)| h != "hostile.test" && p != "/frame").collect();
    assert!(elsewhere.is_empty(), "{elsewhere:?}");
    assert_eq!(seen.ids(), Vec::<&str>::new(), "{:#?}", seen.problems());
    assert_eq!(seen.all("finish")[0]["state"], "done");
}

#[tokio::test(flavor = "multi_thread")]
async fn sites_we_cannot_judge_end_with_a_reason_and_without_problems() {
    for (path, state, reason) in [
        ("wall.test/", "failed", "blocked"),
        ("parked.test/", "failed", "empty"),
        ("closed.test/", "refused", "robots"),
        ("hostile.test/redirect-inside", "refused", "address"),
    ] {
        let Some(r) = audit(path, 5, 60, 5, "").await else { return };
        let seen = r.seen.lock().unwrap();
        let finish = seen.all("finish")[0];
        assert_eq!((finish["state"].as_str(), finish["reason"].as_str()), (Some(state), Some(reason)), "{path}");
        assert!(seen.problems().is_empty() && seen.all("start").is_empty() && seen.inside.is_empty(), "{path}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn continue_false_ends_it_at_once_and_without_another_word() {
    for stop_at in ["start", "problems"] {
        let Some(r) = audit("shop.test/", 50, 120, 15, stop_at).await else { return };
        let seen = r.seen.lock().unwrap();
        assert_eq!(seen.calls.last().unwrap().0, stop_at, "{:?}", seen.calls.iter().map(|(w, _)| w).collect::<Vec<_>>());
        assert!(seen.all("finish").is_empty());
    }
}
