//! Chrome's debugging protocol over a pair of pipes. There is no TCP port, so no page and no other program on the
//! machine can reach the debugger.

use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot};

/// No honest answer is this long; a page that causes one is trying to fill our memory.
const MAX_MESSAGE: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, thiserror::Error)]
pub enum CdpError {
    #[error("the browser is gone")]
    Gone,
    #[error("{0} took too long")]
    Timeout(String),
    #[error("{0}")]
    Refused(String),
}

#[derive(Debug)]
pub struct Event {
    pub session: String,
    pub method: String,
    pub params: Value,
}

type Waiting = Arc<Mutex<Option<HashMap<u64, oneshot::Sender<Result<Value, CdpError>>>>>>;

#[derive(Clone)]
pub struct Cdp {
    out: mpsc::UnboundedSender<Vec<u8>>,
    waiting: Waiting,
    next: Arc<AtomicU64>,
}

impl Cdp {
    pub fn connect(
        mut to_chrome: impl AsyncWrite + Unpin + Send + 'static,
        from_chrome: impl AsyncRead + Unpin + Send + 'static,
    ) -> (Self, mpsc::UnboundedReceiver<Event>) {
        let (out, mut outgoing) = mpsc::unbounded_channel::<Vec<u8>>();
        let (events, incoming) = mpsc::unbounded_channel();
        let waiting: Waiting = Arc::new(Mutex::new(Some(HashMap::new())));
        tokio::spawn(async move {
            while let Some(message) = outgoing.recv().await {
                if to_chrome.write_all(&message).await.is_err() || to_chrome.flush().await.is_err() {
                    break;
                }
            }
        });
        let answers = waiting.clone();
        tokio::spawn(async move {
            let mut from_chrome = BufReader::with_capacity(256 * 1024, from_chrome);
            while let Some(message) = read_message(&mut from_chrome).await {
                let Ok(message) = serde_json::from_slice::<Value>(&message) else { continue };
                if !dispatch(message, &answers, &events) {
                    break;
                }
            }
            // Dropping the senders tells everybody who is still waiting.
            answers.lock().unwrap().take();
        });
        (Self { out, waiting, next: Arc::new(AtomicU64::new(1)) }, incoming)
    }

    pub async fn call(&self, session: &str, method: &str, params: Value) -> Result<Value, CdpError> {
        self.call_within(Duration::from_secs(15), session, method, params).await
    }

    pub async fn call_within(
        &self,
        limit: Duration,
        session: &str,
        method: &str,
        params: Value,
    ) -> Result<Value, CdpError> {
        let (id, answer) = self.send(session, method, params)?;
        match tokio::time::timeout(limit, answer).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(CdpError::Gone),
            Err(_) => {
                if let Some(waiting) = self.waiting.lock().unwrap().as_mut() {
                    waiting.remove(&id);
                }
                Err(CdpError::Timeout(method.to_string()))
            }
        }
    }

    pub fn is_closed(&self) -> bool {
        self.waiting.lock().unwrap().is_none()
    }

    /// Sends a command whose answer nobody needs.
    pub fn tell(&self, session: &str, method: &str, params: Value) {
        let _ = self.send(session, method, params);
    }

    #[allow(clippy::type_complexity)]
    fn send(
        &self,
        session: &str,
        method: &str,
        params: Value,
    ) -> Result<(u64, oneshot::Receiver<Result<Value, CdpError>>), CdpError> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let mut message = json!({ "id": id, "method": method, "params": params });
        if !session.is_empty() {
            message["sessionId"] = session.into();
        }
        let (tx, rx) = oneshot::channel();
        self.waiting.lock().unwrap().as_mut().ok_or(CdpError::Gone)?.insert(id, tx);
        let mut bytes = message.to_string().into_bytes();
        bytes.push(0);
        self.out.send(bytes).map_err(|_| CdpError::Gone)?;
        Ok((id, rx))
    }
}

fn dispatch(mut message: Value, answers: &Waiting, events: &mpsc::UnboundedSender<Event>) -> bool {
    if let Some(id) = message.get("id").and_then(Value::as_u64) {
        let waiter = answers.lock().unwrap().as_mut().and_then(|w| w.remove(&id));
        if let Some(waiter) = waiter {
            let result = match message.get("error") {
                Some(e) => Err(CdpError::Refused(e["message"].as_str().unwrap_or("refused").to_string())),
                None => Ok(message["result"].take()),
            };
            let _ = waiter.send(result);
        }
        return true;
    }
    let Some(method) = message["method"].as_str().map(str::to_string) else { return true };
    let session = message["sessionId"].as_str().unwrap_or("").to_string();
    events.send(Event { session, method, params: message["params"].take() }).is_ok()
}

/// One message, without the zero byte that ends it. None when the pipe is closed or the message is absurdly long.
async fn read_message(from: &mut (impl AsyncBufRead + Unpin)) -> Option<Vec<u8>> {
    let mut message = Vec::new();
    loop {
        let chunk = from.fill_buf().await.ok()?;
        if chunk.is_empty() {
            return None;
        }
        if let Some(end) = chunk.iter().position(|b| *b == 0) {
            message.extend_from_slice(&chunk[..end]);
            from.consume(end + 1);
            return Some(message);
        }
        let n = chunk.len();
        message.extend_from_slice(chunk);
        from.consume(n);
        if message.len() > MAX_MESSAGE {
            return None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;

    #[tokio::test]
    async fn answers_and_events_find_their_way_and_a_closed_pipe_ends_every_wait() {
        let (ours, theirs) = tokio::io::duplex(1024);
        let (read, write) = tokio::io::split(ours);
        let (cdp, mut events) = Cdp::connect(write, read);
        let (mut chrome_in, mut chrome_out) = tokio::io::split(theirs);
        let chrome = tokio::spawn(async move {
            let mut buf = vec![0u8; 1024];
            let n = chrome_in.read(&mut buf).await.unwrap();
            let asked: Value = serde_json::from_slice(&buf[..n - 1]).unwrap();
            assert_eq!((asked["method"].as_str(), asked["sessionId"].as_str()), (Some("A.b"), Some("s")));
            let event = br#"{"method":"X.y","params":{"v":1},"sessionId":"s"}"#;
            chrome_out.write_all(event).await.unwrap();
            chrome_out.write_all(&[0]).await.unwrap();
            let answer = format!("{{\"id\":{},\"result\":{{\"ok\":true}}}}\0", asked["id"]);
            chrome_out.write_all(answer.as_bytes()).await.unwrap();
            let _ = chrome_in.read(&mut buf).await;
        });
        assert_eq!(cdp.call("s", "A.b", json!({})).await.unwrap()["ok"], true);
        let e = events.recv().await.unwrap();
        assert_eq!((e.method.as_str(), e.session.as_str(), e.params["v"].as_i64()), ("X.y", "s", Some(1)));
        assert!(matches!(cdp.call("s", "A.c", json!({})).await, Err(CdpError::Gone)));
        chrome.await.unwrap();
        assert!(matches!(cdp.call("s", "A.d", json!({})).await, Err(CdpError::Gone)));
    }
}
