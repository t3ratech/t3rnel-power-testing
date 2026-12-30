//! The worker's conversation with a service that has bad moments. No browser is needed for these.

use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use t3rnel_power_testing_audit::service::{serve, Service};
use t3rnel_power_testing_audit::{AddressPolicy, Options};
use tokio::net::TcpListener;
use tokio::sync::watch;

/// What the service answers, in order; after the last one there is nothing to do.
type Script = Arc<Mutex<(Vec<(u16, Value)>, Vec<(String, Value)>)>>;

async fn answer(State(script): State<Script>, request: Request) -> Response {
    let what = request.uri().path().rsplit('/').next().unwrap_or("").to_string();
    let body = axum::body::to_bytes(request.into_body(), 1_000_000).await.unwrap();
    let mut s = script.lock().unwrap();
    s.1.push((what, serde_json::from_slice(&body).unwrap_or(Value::Null)));
    let (status, body) = if s.0.is_empty() { (204, Value::Null) } else { s.0.remove(0) };
    (StatusCode::from_u16(status).unwrap(), Json(body)).into_response()
}

fn job() -> Value {
    // An address inside a network: the audit refuses it without a browser and without a request.
    json!({"job_id": "qa_1", "url": "http://10.0.0.1/", "max_problems": 5, "max_seconds": 60, "max_pages": 5, "skip": []})
}

struct Worker {
    script: Script,
    stop: watch::Sender<bool>,
    task: tokio::task::JoinHandle<()>,
}

async fn worker(answers: Vec<(u16, Value)>, chrome: &str) -> Worker {
    let script: Script = Arc::new(Mutex::new((answers, vec![])));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new().fallback(answer).with_state(script.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let options = Options { chrome: PathBuf::from(chrome), user_agent: None, addresses: AddressPolicy::default() };
    let (stop, stopped) = watch::channel(false);
    let service = Service::new(&origin, "k", "w").unwrap();
    let task = tokio::spawn(serve(service, options, Duration::from_millis(50), stopped));
    Worker { script, stop, task }
}

impl Worker {
    fn calls(&self) -> Vec<String> {
        self.script.lock().unwrap().1.iter().map(|(what, _)| what.clone()).collect()
    }

    fn finishes(&self) -> Vec<Value> {
        self.script.lock().unwrap().1.iter().filter(|(what, _)| what == "finish").map(|(_, v)| v.clone()).collect()
    }

    async fn until(&self, enough: impl Fn(&Self) -> bool) {
        let started = Instant::now();
        while !enough(self) {
            assert!(started.elapsed() < Duration::from_secs(20), "{:?}", self.calls());
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn stop(self) {
        self.stop.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(5), self.task).await.expect("it stops when asked").unwrap();
    }
}

#[tokio::test]
async fn errors_do_not_end_it_and_an_inside_address_is_refused() {
    let answers = vec![(404, Value::Null), (401, Value::Null), (500, Value::Null), (200, json!("nonsense")), (200, job())];
    let w = worker(answers, "/bin/false").await;
    w.until(|w| !w.finishes().is_empty()).await;
    let f = &w.finishes()[0];
    assert_eq!((f["state"].as_str(), f["reason"].as_str(), f["pages"].as_u64()), (Some("refused"), Some("address"), Some(0)));
    w.until(|w| w.calls().last().is_some_and(|c| c == "claim")).await;
    assert!(!w.calls().contains(&"start".to_string()));
    w.stop().await;
}

#[tokio::test]
async fn a_finish_that_does_not_arrive_is_sent_again_and_a_lost_job_is_dropped() {
    let w = worker(vec![(200, job()), (503, Value::Null), (204, Value::Null), (200, job()), (409, Value::Null)], "/bin/false").await;
    w.until(|w| w.finishes().len() >= 3 && w.calls().last().is_some_and(|c| c == "claim")).await;
    assert_eq!(w.finishes().len(), 3, "twice for the first job, once for the lost one");
    w.stop().await;
}

#[tokio::test]
async fn asked_to_stop_it_leaves_the_job_to_be_offered_again() {
    // The page is never opened: the "browser" below does not get that far.
    let slow = json!({"job_id": "qa_2", "url": "https://example.com/", "max_problems": 5, "max_seconds": 60, "max_pages": 5});
    // A "browser" that starts and then says nothing.
    let w = worker(vec![(200, slow)], "/usr/bin/yes").await;
    w.until(|w| !w.calls().is_empty()).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let script = w.script.clone();
    w.stop().await;
    assert!(script.lock().unwrap().1.iter().all(|(what, _)| what != "finish"));
}
