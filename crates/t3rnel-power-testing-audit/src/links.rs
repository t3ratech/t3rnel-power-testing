//! Asks, next to the browser and never more than once a second together with it, whether the links work that the
//! browser will not open.

use crate::judge::is_broken;
use crate::site::Link;
use reqwest::{Client, Method};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, Mutex};
use tokio::time::Instant;

/// Lets one request to the site through at a time, with a pause between two.
pub struct Gate {
    last: Mutex<Option<Instant>>,
    pause: Duration,
}

impl Gate {
    pub fn new(pause: Duration) -> Self {
        Self { last: Mutex::new(None), pause }
    }

    pub async fn pass(&self) {
        let mut last = self.last.lock().await;
        if let Some(t) = *last {
            tokio::time::sleep_until(t + self.pause).await;
        }
        *last = Some(Instant::now());
    }
}

pub struct Checker {
    to_do: mpsc::UnboundedSender<Link>,
    broken: mpsc::UnboundedReceiver<(Link, u16)>,
    waiting: Arc<AtomicUsize>,
    given: usize,
    task: tokio::task::JoinHandle<()>,
}

const MOST_LINKS: usize = 80;

impl Checker {
    pub fn start(client: Client, gate: Arc<Gate>) -> Self {
        let (to_do, mut links) = mpsc::unbounded_channel::<Link>();
        let (found, broken) = mpsc::unbounded_channel();
        let waiting = Arc::new(AtomicUsize::new(0));
        let left = waiting.clone();
        let task = tokio::spawn(async move {
            while let Some(link) = links.recv().await {
                if let Some(status) = broken_status(&client, &gate, &link).await {
                    let _ = found.send((link, status));
                }
                left.fetch_sub(1, Ordering::SeqCst);
            }
        });
        Self { to_do, broken, waiting, given: 0, task }
    }

    pub fn wants_more(&self) -> bool {
        self.given < MOST_LINKS && self.waiting.load(Ordering::SeqCst) < 3
    }

    pub fn is_busy(&self) -> bool {
        self.waiting.load(Ordering::SeqCst) > 0
    }

    pub fn add(&mut self, link: Link) {
        self.given += 1;
        self.waiting.fetch_add(1, Ordering::SeqCst);
        let _ = self.to_do.send(link);
    }

    pub fn next_broken(&mut self) -> Option<(Link, u16)> {
        self.broken.try_recv().ok()
    }
}

impl Drop for Checker {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// The status when the server twice says the page is not there. Everything else, also no answer, counts as working.
async fn broken_status(client: &Client, gate: &Gate, link: &Link) -> Option<u16> {
    let mut last = None;
    for method in [Method::HEAD, Method::GET] {
        gate.pass().await;
        let answer = client.request(method, link.url.clone()).send().await.ok()?;
        let status = answer.status().as_u16();
        if !is_broken(status) {
            return None;
        }
        if answer.headers().contains_key("cf-mitigated") {
            return None;
        }
        if !crate::site::Site::new(&link.url).is_same_host(answer.url()) {
            return None;
        }
        if status >= 500 {
            // A server that is only having a bad moment gets another one.
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
        last = Some(status);
    }
    last
}
