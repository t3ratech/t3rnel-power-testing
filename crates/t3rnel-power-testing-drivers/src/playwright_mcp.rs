//! Playwright MCP driver using pinned package or local binary.

use crate::mcp::{McpClient, McpTool, ToolResult};
use crate::session_bridge::extract_image_bytes;
use crate::traits::*;
use async_trait::async_trait;
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub const PLAYWRIGHT_MCP_PKG: &str = "@playwright/mcp@0.0.28";

pub struct PlaywrightMcpDriver {
    client: Option<McpClient>,
    tools: Vec<McpTool>,
    last_url: String,
    last_elements: Vec<Element>,
}

/// The argument name a tool uses for its element reference: `target` when its schema declares
/// one (current Playwright MCP), else the older `ref`.
fn target_key(schema: Option<&Value>) -> &'static str {
    let declared = schema
        .and_then(|s| s.get("properties"))
        .and_then(|p| p.get("target"))
        .is_some();
    if declared {
        "target"
    } else {
        "ref"
    }
}

/// Runs in the page. Does nothing unless the page is a Flutter web app; then waits (up to 10s) for
/// the semantics placeholder Flutter adds once booted, clicks it from the DOM and lets the tree build.
/// Resolves true when semantics were enabled.
pub(crate) const ENABLE_FLUTTER_SEMANTICS_JS: &str = "async () => {
  const flutter = () => document.querySelector('flt-glass-pane, flutter-view, script[src*=\"flutter\"]');
  if (!flutter()) return false;
  for (let i = 0; i < 40; i++) {
    const p = document.querySelector('flt-semantics-placeholder');
    if (p) { p.click(); await new Promise(r => setTimeout(r, 1500)); return true; }
    await new Promise(r => setTimeout(r, 250));
  }
  return false;
}";

const DOM_SUMMARY_JS: &str = "() => {
  const headings = Array.from(document.querySelectorAll('h1,h2,h3')).slice(0, 12).map(h => (h.innerText || '').trim()).filter(Boolean);
  const imagesMissingAlt = Array.from(document.querySelectorAll('img')).filter(i => !i.hasAttribute('alt')).length;
  const forms = document.querySelectorAll('form').length;
  const landmarks = Array.from(document.querySelectorAll('main,nav,header,footer,aside,[role]')).map(e => e.getAttribute('role') || e.tagName.toLowerCase()).slice(0, 16);
  return { headings, imagesMissingAlt, forms, landmarks };
}";

impl PlaywrightMcpDriver {
    pub fn new() -> Self {
        Self {
            client: None,
            tools: vec![],
            last_url: String::new(),
            last_elements: vec![],
        }
    }

    fn has_tool(&self, name: &str) -> bool {
        self.tools.iter().any(|t| t.name == name)
    }

    fn element_args(&self, tool: &str, element: &str, reference: &str, extra: Value) -> Value {
        let schema = self.tools.iter().find(|t| t.name == tool).map(|t| &t.input_schema);
        let mut args = match extra {
            Value::Object(m) => m,
            _ => Default::default(),
        };
        args.insert("element".into(), json!(element));
        args.insert(target_key(schema).into(), json!(reference));
        Value::Object(args)
    }

    async fn enable_flutter_semantics(&self) {
        if self.has_tool("browser_evaluate") {
            let _ = self
                .call(
                    "browser_evaluate",
                    json!({ "function": ENABLE_FLUTTER_SEMANTICS_JS }),
                )
                .await;
        }
    }

    async fn call(&self, name: &str, args: Value) -> Result<ToolResult, DriverError> {
        let client = self.client.as_ref().ok_or(DriverError::Closed)?;
        client.call_tool(name, args).await.map_err(DriverError::from)
    }

    async fn collect_telemetry(&self) -> (Vec<String>, Vec<FailedRequest>, Option<Value>) {
        let mut console_errors = Vec::new();
        if self.has_tool("browser_console_messages") {
            if let Ok(res) = self
                .call("browser_console_messages", json!({ "onlyErrors": true }))
                .await
            {
                for line in res.text.lines() {
                    let trimmed = line.trim();
                    if !trimmed.is_empty() && trimmed.to_ascii_lowercase().contains("error") {
                        console_errors.push(trimmed.chars().take(400).collect());
                    }
                }
            }
        }
        let mut failed_requests = Vec::new();
        if self.has_tool("browser_network_requests") {
            if let Ok(res) = self.call("browser_network_requests", json!({})).await {
                if let Some(arr) = res.json().and_then(|v| v.as_array().cloned()) {
                    for req in arr {
                        let status = req.get("status").and_then(|s| s.as_u64()).map(|s| s as u16);
                        let err = req.get("error").and_then(|e| e.as_str()).map(String::from);
                        if err.is_some() || status.is_some_and(|s| s >= 400) {
                            failed_requests.push(FailedRequest {
                                url: req
                                    .get("url")
                                    .and_then(|u| u.as_str())
                                    .unwrap_or("")
                                    .to_string(),
                                status,
                                error: err,
                            });
                        }
                    }
                } else {
                    for line in res.text.lines() {
                        let t = line.trim();
                        if t.contains(" => 4") || t.contains(" => 5") || t.contains("FAILED") {
                            failed_requests.push(FailedRequest {
                                url: t.chars().take(240).collect(),
                                status: None,
                                error: Some("network error".into()),
                            });
                        }
                    }
                }
            }
        }
        let dom_summary = if self.has_tool("browser_evaluate") {
            self.call("browser_evaluate", json!({ "function": DOM_SUMMARY_JS }))
                .await
                .ok()
                .and_then(|r| r.json())
        } else {
            None
        };
        (console_errors, failed_requests, dom_summary)
    }

    fn parse_playwright_snapshot(
        &mut self,
        res: ToolResult,
        console_errors: Vec<String>,
        failed_requests: Vec<FailedRequest>,
        dom_summary: Option<Value>,
    ) -> Snapshot {
        let raw_text = res.text.clone();
        let mut elements = Vec::new();
        let mut url = self.last_url.clone();
        let mut title = String::new();

        for line in raw_text.lines() {
            let trimmed = line.trim();
            if let Some(u) = trimmed.strip_prefix("- Page URL:") {
                url = u.trim().to_string();
                self.last_url = url.clone();
            } else if let Some(t) = trimmed.strip_prefix("- Page Title:") {
                title = t.trim().to_string();
            } else if let Some(start) = trimmed.find("[ref=") {
                if let Some(end) = trimmed[start + 5..].find(']') {
                    let ref_id = trimmed[start + 5..start + 5 + end].to_string();
                    let label = trimmed[..start].trim_start_matches("- ").trim().to_string();
                    elements.push(Element {
                        reference: ref_id,
                        kind: "aria".into(),
                        role: None,
                        name: label,
                        value: None,
                        placeholder: None,
                        input_type: None,
                        href: None,
                        selector: None,
                        state: None,
                        bounds: None,
                        enabled: true,
                        visible: true,
                    });
                }
            }
        }

        if let Some(v) = res.json() {
            if let Some(arr) = v.get("elements").and_then(|e| e.as_array()) {
                for (i, e) in arr.iter().enumerate() {
                    elements.push(Element {
                        reference: e
                            .get("ref")
                            .and_then(|r| r.as_str())
                            .map(String::from)
                            .unwrap_or_else(|| format!("e{}", i)),
                        kind: e
                            .get("type")
                            .and_then(|t| t.as_str())
                            .unwrap_or("element")
                            .to_string(),
                        role: e.get("role").and_then(|r| r.as_str()).map(String::from),
                        name: e
                            .get("name")
                            .and_then(|n| n.as_str())
                            .unwrap_or("")
                            .to_string(),
                        value: e.get("value").and_then(|x| x.as_str()).map(String::from),
                        placeholder: None,
                        input_type: None,
                        href: e.get("href").and_then(|x| x.as_str()).map(String::from),
                        selector: None,
                        state: None,
                        bounds: None,
                        enabled: true,
                        visible: true,
                    });
                }
            }
        }

        self.last_elements = elements.clone();

        Snapshot {
            url,
            title,
            text_digest: raw_text.chars().take(4000).collect(),
            elements,
            a11y_tree: Some(raw_text),
            console_errors,
            failed_requests,
            build: dom_summary,
            head: None,
        }
    }
}

impl Default for PlaywrightMcpDriver {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl SurfaceDriver for PlaywrightMcpDriver {
    fn name(&self) -> &'static str {
        "playwright-mcp"
    }

    async fn capabilities(&self) -> Capabilities {
        Capabilities {
            can_navigate: true,
            can_snapshot: true,
            can_screenshot: true,
            can_click: true,
            can_fill: true,
            can_type: true,
            can_select: self.has_tool("browser_select_option"),
            can_press: true,
            can_evaluate: self.has_tool("browser_evaluate"),
            can_wait: self.has_tool("browser_wait_for"),
            can_record: false,
            can_set_network: false,
            can_set_geolocation: false,
            can_set_headers: false,
            can_intercept: false,
            can_vault_login: false,
            extra_tools: self.tools.iter().map(|t| t.name.clone()).collect(),
        }
    }

    async fn open(&mut self, session: SessionSpec) -> Result<(), DriverError> {
        if self.client.is_some() {
            return Ok(());
        }
        let env: Vec<(String, String)> = session
            .env
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let client = if which::which("mcp-server-playwright").is_ok() {
            let args: Vec<&str> = if session.headed {
                vec![]
            } else {
                vec!["--headless"]
            };
            McpClient::spawn("mcp-server-playwright", &args, &env).await
        } else {
            let mut args = vec!["--no-install", PLAYWRIGHT_MCP_PKG];
            if !session.headed {
                args.push("--headless");
            }
            McpClient::spawn("npx", &args, &env).await
        }
        .map_err(|e| DriverError::Unavailable(format!("playwright-mcp spawn: {}", e)))?;

        self.tools = client.list_tools().await.map_err(DriverError::from)?;
        self.client = Some(client);

        if let Some((w, h)) = session.viewport {
            if self.has_tool("browser_resize") {
                let _ = self
                    .call("browser_resize", json!({"width": w, "height": h}))
                    .await;
            }
        }
        if let Some(url) = session.start_url {
            let _ = self.act(DriverAction::Navigate { url }).await;
        }
        Ok(())
    }

    async fn snapshot(&mut self) -> Result<Snapshot, DriverError> {
        let res = self.call("browser_snapshot", json!({})).await?;
        res.require_ok().map_err(DriverError::from)?;
        let (console_errors, failed_requests, dom_summary) = self.collect_telemetry().await;
        let mut snap = self.parse_playwright_snapshot(res, console_errors, failed_requests, dom_summary);
        if self.has_tool("browser_evaluate") {
            if let Ok(r) = self
                .call("browser_evaluate", json!({ "function": format!("() => {PAGE_HEAD_JS}") }))
                .await
            {
                snap.head = PageHead::from_tool_text(&r.text);
            }
        }
        Ok(snap)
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
                self.last_url = url.clone();
                let res = self.call("browser_navigate", json!({"url": url})).await?;
                res.require_ok().map_err(DriverError::from)?;
                self.enable_flutter_semantics().await;
                if let Ok(snap) = self.snapshot().await {
                    out.snapshot = Some(snap);
                }
            }
            DriverAction::Click { reference } => {
                let ref_clean = reference.trim_start_matches('@').to_string();
                let element = self
                    .last_elements
                    .iter()
                    .find(|e| e.reference == ref_clean)
                    .map(|e| e.name.clone())
                    .unwrap_or_else(|| ref_clean.clone());
                let res = self
                    .call(
                        "browser_click",
                        self.element_args("browser_click", &element, &ref_clean, json!({})),
                    )
                    .await?;
                res.require_ok().map_err(DriverError::from)?;
                if let Ok(snap) = self.snapshot().await {
                    out.snapshot = Some(snap);
                }
            }
            DriverAction::ClickText { text } => {
                let matched = self
                    .last_elements
                    .iter()
                    .find(|e| e.name.to_lowercase().contains(&text.to_lowercase()))
                    .cloned()
                    .ok_or_else(|| {
                        DriverError::Tool(format!("no element matching '{}'", text))
                    })?;
                let res = self
                    .call(
                        "browser_click",
                        self.element_args("browser_click", &matched.name, &matched.reference, json!({})),
                    )
                    .await?;
                res.require_ok().map_err(DriverError::from)?;
                if let Ok(snap) = self.snapshot().await {
                    out.snapshot = Some(snap);
                }
            }
            DriverAction::Fill { reference, value } => {
                let ref_clean = reference.trim_start_matches('@').to_string();
                let element = self
                    .last_elements
                    .iter()
                    .find(|e| e.reference == ref_clean)
                    .map(|e| e.name.clone())
                    .unwrap_or_else(|| ref_clean.clone());
                let res = self
                    .call(
                        "browser_type",
                        self.element_args(
                            "browser_type",
                            &element,
                            &ref_clean,
                            json!({"text": value, "submit": false}),
                        ),
                    )
                    .await?;
                res.require_ok().map_err(DriverError::from)?;
                if let Ok(snap) = self.snapshot().await {
                    out.snapshot = Some(snap);
                }
            }
            DriverAction::Type { reference, text } => {
                let ref_clean = reference
                    .unwrap_or_default()
                    .trim_start_matches('@')
                    .to_string();
                let res = self
                    .call(
                        "browser_type",
                        self.element_args(
                            "browser_type",
                            &ref_clean,
                            &ref_clean,
                            json!({"text": text, "submit": false}),
                        ),
                    )
                    .await?;
                res.require_ok().map_err(DriverError::from)?;
            }
            DriverAction::Select { reference, value } => {
                let ref_clean = reference.trim_start_matches('@').to_string();
                let res = self
                    .call(
                        "browser_select_option",
                        self.element_args(
                            "browser_select_option",
                            &ref_clean,
                            &ref_clean,
                            json!({"values": [value]}),
                        ),
                    )
                    .await?;
                res.require_ok().map_err(DriverError::from)?;
            }
            DriverAction::Press { key } => {
                let res = self
                    .call("browser_press_key", json!({"key": key}))
                    .await?;
                res.require_ok().map_err(DriverError::from)?;
            }
            DriverAction::Screenshot => {
                let res = self.call("browser_take_screenshot", json!({})).await?;
                res.require_ok().map_err(DriverError::from)?;
                out.screenshot_png = extract_image_bytes(&res);
            }
            DriverAction::Evaluate { script } => {
                if !self.has_tool("browser_evaluate") {
                    return Err(DriverError::Unsupported(
                        "browser_evaluate not exposed".into(),
                    ));
                }
                let res = self
                    .call("browser_evaluate", json!({"function": script}))
                    .await?;
                res.require_ok().map_err(DriverError::from)?;
                if !res.text.is_empty() {
                    out.notes.push(res.text);
                }
            }
            DriverAction::WaitFor {
                description,
                timeout_ms,
            } => {
                if self.has_tool("browser_wait_for") {
                    let res = self
                        .call(
                            "browser_wait_for",
                            json!({"text": description, "time": (timeout_ms / 1000).max(1)}),
                        )
                        .await?;
                    res.require_ok().map_err(DriverError::from)?;
                } else {
                    tokio::time::sleep(std::time::Duration::from_millis(timeout_ms.min(5000)))
                        .await;
                }
            }
            DriverAction::Back => {
                let res = self.call("browser_navigate_back", json!({})).await?;
                res.require_ok().map_err(DriverError::from)?;
            }
            DriverAction::SetViewport { width, height, .. } => {
                if self.has_tool("browser_resize") {
                    let res = self
                        .call("browser_resize", json!({"width": width, "height": height}))
                        .await?;
                    res.require_ok().map_err(DriverError::from)?;
                }
            }
            other => {
                return Err(DriverError::Unsupported(format!(
                    "playwright-mcp does not support {:?}",
                    other
                )))
            }
        }

        let _ = BTreeMap::<String, String>::new();
        Ok(out)
    }

    async fn close(&mut self) -> Result<(), DriverError> {
        if let Some(c) = self.client.take() {
            c.shutdown().await;
        }
        self.tools.clear();
        Ok(())
    }
}

#[cfg(test)]
mod flutter_semantics_tests {
    use super::ENABLE_FLUTTER_SEMANTICS_JS;
    use std::process::Command;

    /// Runs the script in node against a stub DOM; returns (result, placeholder_clicked), or None
    /// when node is not installed.
    fn run(html_has_flutter: bool, has_placeholder: bool) -> Option<(String, bool)> {
        let js = format!(
            "let clicked = false;
             const placeholder = {{ click() {{ clicked = true; }} }};
             globalThis.document = {{ querySelector(sel) {{
               if (sel === 'flt-semantics-placeholder') return {has_placeholder} ? placeholder : null;
               return {html_has_flutter} ? {{}} : null;
             }} }};
             ({script})().then(r => console.log(JSON.stringify([r, clicked])));",
            script = ENABLE_FLUTTER_SEMANTICS_JS
        );
        let out = Command::new("node").arg("-e").arg(js).output().ok()?;
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let v: serde_json::Value =
            serde_json::from_str(String::from_utf8_lossy(&out.stdout).trim()).unwrap();
        Some((v[0].to_string(), v[1].as_bool().unwrap()))
    }

    #[test]
    fn clicks_the_placeholder_on_a_flutter_page() {
        if let Some((r, clicked)) = run(true, true) {
            assert_eq!(r, "true");
            assert!(clicked);
        }
    }

    #[test]
    fn leaves_a_non_flutter_page_alone() {
        if let Some((r, clicked)) = run(false, true) {
            assert_eq!(r, "false");
            assert!(!clicked);
        }
    }
}

#[cfg(test)]
mod target_key_tests {
    use super::target_key;
    use serde_json::json;

    #[test]
    fn current_schema_uses_target() {
        let s = json!({"properties": {"element": {}, "target": {}}, "required": ["target"]});
        assert_eq!(target_key(Some(&s)), "target");
    }

    #[test]
    fn older_schema_uses_ref() {
        let s = json!({"properties": {"element": {}, "ref": {}}});
        assert_eq!(target_key(Some(&s)), "ref");
    }

    #[test]
    fn unknown_schema_falls_back_to_ref() {
        assert_eq!(target_key(None), "ref");
        assert_eq!(target_key(Some(&json!({}))), "ref");
    }
}
