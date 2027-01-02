//! Chrome DevTools Protocol driver using HTTP target discovery and WebSocket JSON-RPC.

use crate::traits::*;
use async_trait::async_trait;
use futures::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicI64, Ordering};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

pub struct CdpDriver {
    session: Option<CdpSession>,
    last_elements: Vec<Element>,
    next_id: AtomicI64,
}

struct CdpSession {
    http: reqwest::Client,
    debug_port: u16,
    ws: Option<WebSocketStream<MaybeTlsStream<TcpStream>>>,
}

impl CdpDriver {
    pub fn new() -> Self {
        Self {
            session: None,
            last_elements: vec![],
            next_id: AtomicI64::new(1),
        }
    }

    async fn ensure_ws(&mut self) -> Result<(), DriverError> {
        let s = self.session.as_mut().ok_or(DriverError::Closed)?;
        if s.ws.is_some() {
            return Ok(());
        }
        let list_url = format!("http://127.0.0.1:{}/json/list", s.debug_port);
        let list: Vec<Value> = s
            .http
            .get(&list_url)
            .send()
            .await
            .map_err(|e| DriverError::Transport(e.to_string()))?
            .json()
            .await
            .map_err(|e| DriverError::Transport(e.to_string()))?;

        let ws_url = list
            .iter()
            .find(|t| t.get("type").and_then(|x| x.as_str()) == Some("page"))
            .and_then(|p| p.get("webSocketDebuggerUrl").and_then(|u| u.as_str()))
            .map(String::from)
            .ok_or_else(|| DriverError::Unavailable("no page webSocketDebuggerUrl found".into()))?;

        let (stream, _) = connect_async(&ws_url)
            .await
            .map_err(|e| DriverError::Transport(format!("cdp ws connect: {}", e)))?;
        s.ws = Some(stream);
        Ok(())
    }

    async fn cdp_call(&mut self, method: &str, params: Value) -> Result<Value, DriverError> {
        self.ensure_ws().await?;
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let payload = json!({ "id": id, "method": method, "params": params }).to_string();
        let s = self.session.as_mut().ok_or(DriverError::Closed)?;
        let ws = s.ws.as_mut().ok_or(DriverError::Closed)?;

        ws.send(Message::Text(payload.into()))
            .await
            .map_err(|e| DriverError::Transport(format!("cdp ws send: {}", e)))?;

        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            let msg_opt = tokio::time::timeout_at(deadline, ws.next())
                .await
                .map_err(|_| DriverError::Timeout(method.to_string()))?;
            let Some(msg_res) = msg_opt else {
                s.ws = None;
                return Err(DriverError::Closed);
            };
            let msg = msg_res.map_err(|e| DriverError::Transport(e.to_string()))?;
            if let Message::Text(txt) = msg {
                let parsed: Value = match serde_json::from_str(&txt) {
                    Ok(v) => v,
                    Err(_) => continue,
                };
                if parsed.get("id").and_then(|v| v.as_i64()) == Some(id) {
                    if let Some(err) = parsed.get("error") {
                        return Err(DriverError::Tool(
                            err.get("message")
                                .and_then(|m| m.as_str())
                                .unwrap_or("cdp error")
                                .to_string(),
                        ));
                    }
                    return Ok(parsed.get("result").cloned().unwrap_or(Value::Null));
                }
            }
        }
    }

    /// Best effort: a navigation that replaces the document while we wait ends the script, so ask twice.
    async fn settle(&mut self) {
        if self.eval_json(crate::traits::SETTLE_JS).await.is_err() {
            let _ = self.eval_json(crate::traits::SETTLE_JS).await;
        }
    }

    async fn eval_json(&mut self, expr: &str) -> Result<Value, DriverError> {
        let res = self
            .cdp_call(
                "Runtime.evaluate",
                json!({
                    "expression": expr,
                    "returnByValue": true,
                    "awaitPromise": true
                }),
            )
            .await?;
        // A script that throws is a failed action, not an empty answer.
        if let Some(thrown) = res.get("exceptionDetails") {
            let said = thrown
                .pointer("/exception/description")
                .or_else(|| thrown.pointer("/exception/value"))
                .or_else(|| thrown.get("text"))
                .and_then(Value::as_str)
                .unwrap_or("the script threw");
            return Err(DriverError::Tool(said.to_string()));
        }
        Ok(res
            .pointer("/result/value")
            .cloned()
            .unwrap_or(Value::Null))
    }
}

impl Default for CdpDriver {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl SurfaceDriver for CdpDriver {
    fn name(&self) -> &'static str {
        "cdp"
    }

    async fn capabilities(&self) -> Capabilities {
        Capabilities {
            can_navigate: true,
            can_snapshot: true,
            can_screenshot: true,
            can_click: true,
            can_fill: true,
            can_type: false,
            can_select: false,
            can_press: false,
            can_evaluate: true,
            can_wait: true,
            can_record: false,
            can_set_network: false,
            can_set_geolocation: true,
            can_set_headers: false,
            can_intercept: false,
            can_vault_login: false,
            extra_tools: vec![],
        }
    }

    async fn open(&mut self, session: SessionSpec) -> Result<(), DriverError> {
        let port: u16 = session
            .env
            .get("CDP_PORT")
            .and_then(|p| p.parse().ok())
            .or_else(|| {
                std::env::var("T3PT_CDP_PORT")
                    .ok()
                    .and_then(|p| p.parse().ok())
            })
            .unwrap_or(9222);
        let http = reqwest::Client::new();
        let version = http
            .get(format!("http://127.0.0.1:{}/json/version", port))
            .timeout(std::time::Duration::from_secs(5))
            .send()
            .await
            .map_err(|e| DriverError::Unavailable(format!("cdp endpoint on :{} — {}", port, e)))?;
        if !version.status().is_success() {
            return Err(DriverError::Unavailable(format!(
                "cdp HTTP {}",
                version.status()
            )));
        }
        self.session = Some(CdpSession {
            http,
            debug_port: port,
            ws: None,
        });
        let _ = self.cdp_call("Page.enable", json!({})).await;
        let _ = self.cdp_call("Runtime.enable", json!({})).await;
        if let Some((w, h)) = session.viewport {
            let _ = self
                .act(DriverAction::SetViewport {
                    width: w,
                    height: h,
                    device_scale: None,
                    mobile: None,
                })
                .await;
        }
        if let Some(url) = session.start_url {
            let _ = self.act(DriverAction::Navigate { url }).await;
        }
        Ok(())
    }

    async fn snapshot(&mut self) -> Result<Snapshot, DriverError> {
        let js = r#"(() => {
            const flat = (s) => (s || '').replace(/\s+/g, ' ').trim();
            // The name a screen reader would give: what labels it, else its words or its picture.
            const nameOf = (el) => {
                const referred = flat((el.getAttribute('aria-labelledby') || '').split(/\s+/)
                    .map((id) => (id && document.getElementById(id)?.textContent) || '').join(' '));
                const given = referred || flat(el.getAttribute('aria-label'));
                if (given) return given;
                const field = el.matches('input,select,textarea');
                const own = field
                    ? flat(Array.from(el.labels || []).map((l) => l.textContent).join(' '))
                        || (['submit', 'button', 'reset'].includes(el.type) ? flat(el.value) : '')
                    // `innerText` is empty for what `visibility: hidden` hides, such as a closed menu. Its words
                    // are still its name, and reporting it as unnamed would be false.
                    : flat(el.innerText) || (el.checkVisibility({ visibilityProperty: true }) ? '' : flat(el.textContent));
                if (own) return own;
                const picture = [el, ...(field ? [] : el.querySelectorAll('img[alt],[aria-label],svg>title'))]
                    .map((p) => flat(p.getAttribute('alt') || p.getAttribute('aria-label') || (p === el ? '' : p.textContent)))
                    .find(Boolean);
                return picture || flat(el.getAttribute('title')) || flat(el.getAttribute('placeholder')) || flat(el.name);
            };
            // Refs from the last snapshot would otherwise point at two elements.
            document.querySelectorAll('[data-t3pt-ref]').forEach((el) => el.removeAttribute('data-t3pt-ref'));
            const els = Array.from(document.querySelectorAll('a,button,input,select,textarea,[role="button"]')).slice(0, 120).map((el, i) => {
                const r = el.getBoundingClientRect();
                el.setAttribute('data-t3pt-ref', 'e' + i);
                return {
                    ref: 'e' + i,
                    type: el.tagName.toLowerCase(),
                    role: el.getAttribute('role'),
                    name: nameOf(el).slice(0, 120),
                    value: el.type === 'password' ? null : el.value || null,
                    inputType: el.tagName === 'INPUT' ? el.type : null,
                    placeholder: el.getAttribute('placeholder'),
                    href: el.getAttribute('href'),
                    bounds: { x: r.x, y: r.y, width: r.width, height: r.height },
                    enabled: !el.disabled,
                    visible: r.width > 0 && r.height > 0
                };
            });
            return {
                url: location.href,
                title: document.title,
                text: (document.body ? document.body.innerText : '').slice(0, 4000),
                elements: els
            };
        })()"#;

        let data = self.eval_json(js).await?;
        let head = serde_json::from_value(self.eval_json(PAGE_HEAD_JS).await?).ok();
        let mut elements = Vec::new();
        if let Some(arr) = data.get("elements").and_then(|e| e.as_array()) {
            for e in arr {
                elements.push(Element {
                    reference: e
                        .get("ref")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string(),
                    kind: e
                        .get("type")
                        .and_then(|x| x.as_str())
                        .unwrap_or("element")
                        .to_string(),
                    role: e.get("role").and_then(|x| x.as_str()).map(String::from),
                    name: e
                        .get("name")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string(),
                    value: e.get("value").and_then(|x| x.as_str()).map(String::from),
                    placeholder: e.get("placeholder").and_then(|x| x.as_str()).map(String::from),
                    input_type: e.get("inputType").and_then(|x| x.as_str()).map(String::from),
                    href: e.get("href").and_then(|x| x.as_str()).map(String::from),
                    selector: e
                        .get("ref")
                        .and_then(|x| x.as_str())
                        .map(|r| format!("[data-t3pt-ref=\"{}\"]", r)),
                    state: e.get("state").and_then(|x| x.as_str()).map(String::from),
                    bounds: e
                        .get("bounds")
                        .and_then(|b| serde_json::from_value(b.clone()).ok()),
                    enabled: e.get("enabled").and_then(|b| b.as_bool()).unwrap_or(true),
                    visible: e.get("visible").and_then(|b| b.as_bool()).unwrap_or(true),
                });
            }
        }
        self.last_elements = elements.clone();

        Ok(Snapshot {
            url: data
                .get("url")
                .and_then(|u| u.as_str())
                .unwrap_or("")
                .to_string(),
            title: data
                .get("title")
                .and_then(|t| t.as_str())
                .unwrap_or("")
                .to_string(),
            text_digest: data
                .get("text")
                .and_then(|t| t.as_str())
                .unwrap_or("")
                .to_string(),
            elements,
            a11y_tree: None,
            console_errors: vec![],
            failed_requests: vec![],
            build: None,
            head,
        })
    }

    async fn act(&mut self, action: DriverAction) -> Result<ActResult, DriverError> {
        let mut out = ActResult {
            ok: true,
            error: None,
            snapshot: None,
            screenshot_png: None,
            notes: vec![],
        };

        match action {
            DriverAction::Navigate { url } => {
                if self.ensure_ws().await.is_ok() {
                    self.cdp_call("Page.navigate", json!({ "url": url })).await?;
                } else {
                    let s = self.session.as_ref().ok_or(DriverError::Closed)?;
                    let endpoint = format!(
                        "http://127.0.0.1:{}/json/new?{}",
                        s.debug_port,
                        urlencoding::encode(&url)
                    );
                    let resp = match s.http.put(&endpoint).send().await {
                        Ok(r) => r,
                        Err(_) => s
                            .http
                            .get(&endpoint)
                            .send()
                            .await
                            .map_err(|e| DriverError::Transport(e.to_string()))?,
                    };
                    if !resp.status().is_success() {
                        return Err(DriverError::Tool(format!(
                            "cdp new target HTTP {}",
                            resp.status()
                        )));
                    }
                }
                tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                self.settle().await;
                if let Ok(snap) = self.snapshot().await {
                    out.snapshot = Some(snap);
                }
            }
            DriverAction::Click { reference } => {
                let ref_clean = reference.trim_start_matches('@');
                let css = reference
                    .strip_prefix("css=")
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("[data-t3pt-ref=\"{}\"]", ref_clean));
                let sel = serde_json::to_string(&css).unwrap_or_default();
                let _ = self
                    .eval_json(&format!(
                        "(() => {{ const el = document.querySelector({}); if (!el) throw 'not found'; el.click(); return true; }})()",
                        sel
                    ))
                    .await?;
                self.settle().await;
                if let Ok(snap) = self.snapshot().await {
                    out.snapshot = Some(snap);
                }
            }
            DriverAction::ClickText { text } => {
                let target_js = serde_json::to_string(&text).unwrap_or_default();
                let _ = self
                    .eval_json(&format!(
                        "(() => {{ const q = {}.toLowerCase(); const el = Array.from(document.querySelectorAll('a,button,[role=button]')).find(e => (e.innerText||'').toLowerCase().includes(q)); if (!el) throw 'not found'; el.click(); return true; }})()",
                        target_js
                    ))
                    .await?;
                self.settle().await;
                if let Ok(snap) = self.snapshot().await {
                    out.snapshot = Some(snap);
                }
            }
            DriverAction::Fill { reference, value } => {
                let ref_clean = reference.trim_start_matches('@');
                let sel = serde_json::to_string(&format!("[data-t3pt-ref=\"{}\"]", ref_clean))
                    .unwrap_or_default();
                let val_js = serde_json::to_string(&value).unwrap_or_default();
                let _ = self
                    .eval_json(&format!(
                        "(() => {{ const el = document.querySelector({}); if (!el) throw 'not found'; el.focus(); el.value = {}; el.dispatchEvent(new Event('input', {{bubbles:true}})); el.dispatchEvent(new Event('change', {{bubbles:true}})); return true; }})()",
                        sel, val_js
                    ))
                    .await?;
                self.settle().await;
                if let Ok(snap) = self.snapshot().await {
                    out.snapshot = Some(snap);
                }
            }
            DriverAction::Screenshot => {
                let res = self
                    .cdp_call("Page.captureScreenshot", json!({ "format": "png" }))
                    .await?;
                if let Some(b64) = res.get("data").and_then(|d| d.as_str()) {
                    out.screenshot_png =
                        base64::Engine::decode(&base64::engine::general_purpose::STANDARD, b64)
                            .ok();
                }
            }
            DriverAction::Evaluate { script } => {
                let val = self.eval_json(&script).await?;
                if !val.is_null() {
                    out.notes.push(val.to_string());
                }
            }
            DriverAction::Reload => {
                self.cdp_call("Page.reload", json!({})).await?;
            }
            DriverAction::Back => {
                let _ = self.eval_json("history.back()").await?;
            }
            DriverAction::Forward => {
                let _ = self.eval_json("history.forward()").await?;
            }
            DriverAction::SetViewport {
                width,
                height,
                device_scale,
                mobile,
            } => {
                self.cdp_call(
                    "Emulation.setDeviceMetricsOverride",
                    json!({
                        "width": width,
                        "height": height,
                        "deviceScaleFactor": device_scale.unwrap_or(1.0),
                        "mobile": mobile.unwrap_or(false)
                    }),
                )
                .await?;
            }
            DriverAction::SetGeolocation { lat, lon } => {
                self.cdp_call(
                    "Emulation.setGeolocationOverride",
                    json!({ "latitude": lat, "longitude": lon, "accuracy": 25 }),
                )
                .await?;
            }
            DriverAction::WaitFor {
                description,
                timeout_ms,
            } => {
                let deadline =
                    tokio::time::Instant::now() + std::time::Duration::from_millis(timeout_ms);
                let q = description.to_lowercase();
                loop {
                    if let Ok(snap) = self.snapshot().await {
                        if snap.text_digest.to_lowercase().contains(&q) {
                            out.snapshot = Some(snap);
                            break;
                        }
                    }
                    if tokio::time::Instant::now() >= deadline {
                        return Err(DriverError::Timeout(description));
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(400)).await;
                }
            }
            other => {
                return Err(DriverError::Unsupported(format!(
                    "cdp does not implement {:?}",
                    other
                )))
            }
        }
        Ok(out)
    }

    async fn close(&mut self) -> Result<(), DriverError> {
        self.session = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn cdp_driver_capabilities_and_unreachable_endpoint_handling() {
        let mut drv = CdpDriver::new();
        assert_eq!(drv.name(), "cdp");
        let caps = drv.capabilities().await;
        assert!(caps.can_navigate);
        assert!(caps.can_evaluate);
        assert!(caps.can_screenshot);
        assert!(caps.can_set_geolocation);

        // Bind and drop an ephemeral listener so we guarantee a closed local port.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let closed_port = listener.local_addr().unwrap().port();
        drop(listener);

        let mut spec = SessionSpec::default();
        spec.env.insert("CDP_PORT".into(), closed_port.to_string());
        let err = drv.open(spec).await.unwrap_err();
        assert!(matches!(err, DriverError::Unavailable(_)));
    }
}
