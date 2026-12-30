//! Takes jobs from a service, one at a time, and reports to it while it works.

use crate::audit::{run, Options, Reporter};
use crate::model::{Finish, Job, Problem, State, StoppedBy};
use anyhow::{bail, Context};
use reqwest::{Method, StatusCode};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::watch;
use url::Url;

const LONGEST_WAIT: Duration = Duration::from_secs(60);
const BETWEEN_PROGRESS: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub struct Service {
    origin: Url,
    key: String,
    worker: String,
    http: reqwest::Client,
}

enum Answer {
    Yes(Value),
    /// The service does not know this job, or not any more.
    Gone,
    /// No connection, or an error on the other side. It may work later.
    Later(String),
}

enum Claim {
    Job(Job),
    Nothing,
    Trouble(String),
}

impl Service {
    pub fn new(origin: &str, key: &str, worker: &str) -> anyhow::Result<Self> {
        let origin = Url::parse(origin).context("the service address is not an address")?;
        let on_this_machine = origin.host_str() == Some("127.0.0.1");
        if origin.scheme() != "https" && !on_this_machine {
            bail!("the service address must start with https://, because the key is sent to it");
        }
        if key.trim().is_empty() {
            bail!("the key is empty");
        }
        let http = reqwest::Client::builder()
            .user_agent(crate::PRODUCT)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(25))
            .build()?;
        Ok(Self { origin, key: key.trim().to_string(), worker: worker.to_string(), http })
    }

    fn request(&self, method: Method, path: &str) -> anyhow::Result<reqwest::RequestBuilder> {
        let url = self.origin.join(&format!("/v1/quick-audit/worker/{path}"))?;
        Ok(self.http.request(method, url).bearer_auth(&self.key))
    }

    async fn claim(&self) -> Claim {
        let asked = match self.request(Method::POST, "claim") {
            Ok(r) => r.json(&json!({"worker": self.worker})).send().await,
            Err(e) => return Claim::Trouble(e.to_string()),
        };
        match asked {
            Ok(r) if r.status() == StatusCode::NO_CONTENT => Claim::Nothing,
            Ok(r) if r.status() == StatusCode::OK => match r.json::<Job>().await {
                Ok(job) if is_plain_id(&job.job_id) => Claim::Job(job),
                Ok(_) => Claim::Trouble("a job without a usable id".into()),
                Err(_) => Claim::Trouble("a job that could not be read".into()),
            },
            Ok(r) if r.status() == StatusCode::UNAUTHORIZED => Claim::Trouble("the service refuses the key (401)".into()),
            Ok(r) => Claim::Trouble(format!("the service answers {}", r.status().as_u16())),
            Err(e) => Claim::Trouble(no_address(e)),
        }
    }

    async fn send(&self, job: &str, method: Method, what: &str, body: &Body<'_>) -> Answer {
        let request = match self.request(method, &format!("jobs/{job}/{what}")) {
            Ok(r) => r,
            Err(e) => return Answer::Later(e.to_string()),
        };
        let request = match body {
            Body::Json(v) => request.json(v),
            Body::Jpeg(bytes) => request.header("content-type", "image/jpeg").body(bytes.to_vec()),
        };
        match request.send().await {
            Ok(r) if r.status().is_success() => Answer::Yes(r.json().await.unwrap_or(Value::Null)),
            Ok(r) if r.status().as_u16() == 429 || r.status().is_server_error() => {
                Answer::Later(format!("the service answers {}", r.status().as_u16()))
            }
            // 404 and 409: the job is not ours any more. 401 and other refusals will not get better by asking again.
            Ok(r) => {
                tracing::warn!(job, what, status = r.status().as_u16(), "the service refuses");
                Answer::Gone
            }
            Err(e) => Answer::Later(no_address(e)),
        }
    }

    async fn send_patiently(&self, job: &str, method: Method, what: &str, body: Body<'_>, waits: &[u64]) -> Answer {
        let mut answer = self.send(job, method.clone(), what, &body).await;
        for wait in waits {
            let Answer::Later(why) = &answer else { break };
            tracing::warn!(job, what, why, "trying again");
            tokio::time::sleep(Duration::from_secs(*wait)).await;
            answer = self.send(job, method.clone(), what, &body).await;
        }
        answer
    }
}

enum Body<'a> {
    Json(Value),
    Jpeg(&'a [u8]),
}

/// The id becomes part of an address.
fn is_plain_id(id: &str) -> bool {
    (1..=100).contains(&id.len()) && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn no_address(e: reqwest::Error) -> String {
    let e = e.without_url();
    if e.is_timeout() {
        "the service took too long".into()
    } else {
        format!("no connection to the service: {e}")
    }
}

fn goes_on(answer: &Answer) -> bool {
    match answer {
        Answer::Yes(v) => v["continue"].as_bool().unwrap_or(true),
        Answer::Gone => false,
        // The audit is worth finishing: the connection may be back by then.
        Answer::Later(_) => true,
    }
}

struct JobReporter {
    service: Service,
    job: String,
    last_progress: Option<Instant>,
    /// Problems the service has not heard of yet.
    unsent: Vec<(Problem, Option<Vec<u8>>)>,
    told: usize,
    sending: Arc<AtomicBool>,
}

impl JobReporter {
    fn new(service: &Service, job: &str, sending: Arc<AtomicBool>) -> Self {
        Self { service: service.clone(), job: job.into(), last_progress: None, unsent: vec![], told: 0, sending }
    }

    async fn deliver(&mut self, waits: &[u64]) -> bool {
        self.sending.store(true, Ordering::SeqCst);
        let mut go_on = true;
        while let Some((problem, picture)) = self.unsent.first() {
            let body = Body::Json(json!({ "problems": [problem] }));
            let answer = self.service.send_patiently(&self.job, Method::POST, "problems", body, waits).await;
            if matches!(answer, Answer::Later(_)) {
                break;
            }
            go_on = goes_on(&answer);
            if let Answer::Yes(v) = &answer {
                self.told += 1;
                let id = v["ids"][0].as_str().filter(|id| is_plain_id(id));
                if let (Some(id), Some(picture)) = (id, picture) {
                    let what = format!("problems/{id}/image");
                    self.service.send_patiently(&self.job, Method::PUT, &what, Body::Jpeg(picture), &[1]).await;
                }
            }
            self.unsent.remove(0);
            if !go_on {
                break;
            }
        }
        self.sending.store(false, Ordering::SeqCst);
        go_on
    }

    async fn finish(&mut self, finish: &Finish) {
        let waits = [2, 5, 10, 20, 30];
        if self.deliver(&waits).await {
            self.sending.store(true, Ordering::SeqCst);
            self.service.send_patiently(&self.job, Method::POST, "finish", Body::Json(json!(finish)), &waits).await;
            self.sending.store(false, Ordering::SeqCst);
        }
    }
}

impl Reporter for JobReporter {
    async fn start(&mut self, fingerprint: Option<&str>, final_url: &str, title: &str) -> bool {
        let body = Body::Json(json!({"fingerprint": fingerprint, "final_url": final_url, "title": title}));
        goes_on(&self.service.send_patiently(&self.job, Method::POST, "start", body, &[1, 3, 6]).await)
    }

    async fn progress(&mut self, pages: usize, checking: &str) -> bool {
        if self.last_progress.is_some_and(|t| t.elapsed() < BETWEEN_PROGRESS) {
            return true;
        }
        self.last_progress = Some(Instant::now());
        let body = Body::Json(json!({"pages": pages, "checking": checking}));
        goes_on(&self.service.send(&self.job, Method::POST, "progress", &body).await)
    }

    async fn problem(&mut self, problem: &Problem, picture: Option<&[u8]>) -> bool {
        self.unsent.push((problem.clone(), picture.map(<[u8]>::to_vec)));
        self.deliver(&[1, 3]).await
    }
}

/// Ends when we are asked to stop, or when nobody is left who could ask.
async fn stopped(stop: &mut watch::Receiver<bool>) {
    let _ = stop.wait_for(|s| *s).await;
}

/// Works until `stop` becomes true. Nothing that goes wrong ends it.
pub async fn serve(service: Service, options: Options, every: Duration, mut stop: watch::Receiver<bool>) {
    let options = Arc::new(options);
    let mut wait = every;
    let mut last_trouble = String::new();
    while !*stop.borrow() {
        match service.claim().await {
            Claim::Job(job) => {
                last_trouble.clear();
                wait = every;
                work(&service, job, options.clone(), &mut stop).await;
                continue;
            }
            Claim::Nothing => {
                if !last_trouble.is_empty() {
                    tracing::info!("the service answers again");
                    last_trouble.clear();
                }
                wait = every;
            }
            Claim::Trouble(why) => {
                // Said once, not every minute.
                if why != last_trouble {
                    tracing::warn!("waiting: {why}");
                    last_trouble = why;
                }
                wait = (wait * 2).min(LONGEST_WAIT);
            }
        }
        tokio::select! {
            () = tokio::time::sleep(wait) => {}
            () = stopped(&mut stop) => {}
        }
    }
}

async fn work(service: &Service, job: Job, options: Arc<Options>, stop: &mut watch::Receiver<bool>) {
    let id = job.job_id.clone();
    tracing::info!(job = id, "started");
    let sending = Arc::new(AtomicBool::new(false));
    let mut reporter = JobReporter::new(service, &id, sending.clone());
    // A task of its own, so that a mistake in our code costs one job and not the process.
    let mut task = tokio::spawn(async move {
        let finish = run(&job, &options, &mut reporter).await;
        match &finish {
            Some(finish) => {
                reporter.finish(finish).await;
                tracing::info!(job = job.job_id, state = ?finish.state, reason = finish.reason, seconds = finish.seconds, pages = finish.pages, problems = reporter.told, "finished");
            }
            None => tracing::info!(job = job.job_id, problems = reporter.told, "dropped, as the service asked"),
        }
    });
    tokio::select! {
        done = &mut task => {
            if done.is_err() {
                tracing::error!(job = id, "the audit failed inside");
                let finish = Finish { state: State::Failed, stopped_by: StoppedBy::Finished, reason: Some("error".into()), seconds: 0, pages: 0 };
                JobReporter::new(service, &id, Arc::default()).finish(&finish).await;
            }
        }
        () = stopped(stop) => {
            // Without a finish the service offers the job again. What is being sent at this moment is sent first.
            let patience = Instant::now() + Duration::from_secs(20);
            while sending.load(Ordering::SeqCst) && Instant::now() < patience && !task.is_finished() {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            task.abort();
            let _ = task.await;
            tracing::info!(job = id, "stopped; the job is left for later");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_key_only_goes_over_https() {
        assert!(Service::new("https://service.example", "k", "w").is_ok());
        assert!(Service::new("http://service.example", "k", "w").is_err());
        assert!(Service::new("https://service.example", " ", "w").is_err());
    }

    #[test]
    fn a_job_id_cannot_change_the_address() {
        assert!(is_plain_id("qa_01-AB"));
        for id in ["", "../claim", "a/b", "a?b", "ü"] {
            assert!(!is_plain_id(id), "{id}");
        }
    }

    #[test]
    fn only_a_clear_no_or_a_lost_job_stops_the_audit() {
        assert!(goes_on(&Answer::Yes(json!({"continue": true}))) && goes_on(&Answer::Yes(Value::Null)));
        assert!(goes_on(&Answer::Later("x".into())));
        assert!(!goes_on(&Answer::Yes(json!({"continue": false}))) && !goes_on(&Answer::Gone));
    }
}
