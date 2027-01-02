//! Flutter Web driver wrapping Playwright MCP (with CDP fallback) to automatically activate
//! `<flt-semantics-placeholder>` and merge Flutter CanvasKit/HTML semantics trees into snapshots.

use crate::cdp::CdpDriver;
use crate::playwright_mcp::{PlaywrightMcpDriver, ENABLE_FLUTTER_SEMANTICS_JS};
use crate::traits::*;
use async_trait::async_trait;
use serde_json::{json, Value};

const FLUTTER_SEMANTICS_TREE_JS: &str = "() => {
  const isFlutter = Boolean(
    document.querySelector('flt-glass-pane, flutter-view, script[src*=\"flutter\"]')
  );
  if (!isFlutter) {
    return { is_flutter: false, renderer: null, semantics_enabled: false, nodes: [] };
  }
  const hasCanvas = Boolean(document.querySelector('flt-canvas-container canvas, flutter-view canvas'));
  const hasPlaceholder = Boolean(document.querySelector('flt-semantics-placeholder'));
  const semNodes = Array.from(
    document.querySelectorAll('flt-semantics-host flt-semantics, flt-semantics-host [role]')
  ).slice(0, 200);
  const nodes = semNodes.map((el, i) => {
    const r = el.getBoundingClientRect();
    const role = el.getAttribute('role') || el.tagName.toLowerCase();
    const name = (
      el.getAttribute('aria-label') ||
      el.getAttribute('flt-tappable') && (el.innerText || '') ||
      el.innerText ||
      ''
    ).trim().slice(0, 140);
    return {
      ref: 'flt' + i,
      role,
      name,
      enabled: el.getAttribute('aria-disabled') !== 'true',
      visible: r.width > 0 && r.height > 0,
      bounds: { x: r.x, y: r.y, width: r.width, height: r.height }
    };
  });
  return {
    is_flutter: true,
    renderer: hasCanvas ? 'canvaskit' : 'html',
    semantics_enabled: nodes.length > 0 || !hasPlaceholder,
    nodes
  };
}";

enum InnerBackend {
    None,
    Playwright(Box<PlaywrightMcpDriver>),
    Cdp(Box<CdpDriver>),
}

pub struct FlutterWebDriver {
    backend: InnerBackend,
    last_flutter_detected: bool,
    last_semantics_enabled: bool,
}

impl FlutterWebDriver {
    pub fn new() -> Self {
        Self {
            backend: InnerBackend::None,
            last_flutter_detected: false,
            last_semantics_enabled: false,
        }
    }

    async fn inner_act(&mut self, action: DriverAction) -> Result<ActResult, DriverError> {
        match &mut self.backend {
            InnerBackend::Playwright(p) => p.act(action).await,
            InnerBackend::Cdp(c) => c.act(action).await,
            InnerBackend::None => Err(DriverError::Closed),
        }
    }

    async fn inner_snapshot(&mut self) -> Result<Snapshot, DriverError> {
        match &mut self.backend {
            InnerBackend::Playwright(p) => p.snapshot().await,
            InnerBackend::Cdp(c) => c.snapshot().await,
            InnerBackend::None => Err(DriverError::Closed),
        }
    }

    async fn activate_flutter_semantics(&mut self) {
        let caps = self.capabilities().await;
        if !caps.can_evaluate {
            return;
        }
        let _ = self
            .inner_act(DriverAction::Evaluate {
                script: ENABLE_FLUTTER_SEMANTICS_JS.to_string(),
            })
            .await;
    }

    async fn enrich_snapshot(&mut self, mut base: Snapshot) -> Snapshot {
        let caps = self.capabilities().await;
        if !caps.can_evaluate {
            return base;
        }
        if let Ok(res) = self
            .inner_act(DriverAction::Evaluate {
                script: FLUTTER_SEMANTICS_TREE_JS.to_string(),
            })
            .await
        {
            for note in &res.notes {
                if let Some(v) = parse_eval_json(note) {
                    let (detected, enabled, enriched) = merge_flutter_semantics(base, &v);
                    self.last_flutter_detected = detected;
                    self.last_semantics_enabled = enabled;
                    base = enriched;
                    break;
                }
            }
        }
        base
    }
}

impl Default for FlutterWebDriver {
    fn default() -> Self {
        Self::new()
    }
}

fn parse_eval_json(raw: &str) -> Option<Value> {
    let trimmed = raw.trim();
    if trimmed.starts_with('{') {
        return serde_json::from_str(trimmed).ok();
    }
    if let Some(start) = trimmed.find('{') {
        if let Some(end) = trimmed.rfind('}') {
            if end > start {
                return serde_json::from_str(&trimmed[start..=end]).ok();
            }
        }
    }
    None
}

/// Merges evaluated Flutter semantics tree JSON into a base `Snapshot`.
/// Returns `(is_flutter, semantics_enabled, enriched_snapshot)`.
pub fn merge_flutter_semantics(mut base: Snapshot, sem: &Value) -> (bool, bool, Snapshot) {
    let is_flutter = sem
        .get("is_flutter")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let semantics_enabled = sem
        .get("semantics_enabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if !is_flutter {
        return (false, false, base);
    }

    let renderer = sem
        .get("renderer")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown");

    let mut flt_lines = Vec::new();
    if let Some(nodes) = sem.get("nodes").and_then(|v| v.as_array()) {
        for (idx, n) in nodes.iter().enumerate() {
            let reference = n
                .get("ref")
                .and_then(|r| r.as_str())
                .map(String::from)
                .unwrap_or_else(|| format!("flt{}", idx));
            let role = n
                .get("role")
                .and_then(|r| r.as_str())
                .map(String::from);
            let name = n
                .get("name")
                .and_then(|s| s.as_str())
                .unwrap_or("")
                .to_string();
            let bounds = n
                .get("bounds")
                .and_then(|b| serde_json::from_value::<Bounds>(b.clone()).ok());
            let enabled = n.get("enabled").and_then(|b| b.as_bool()).unwrap_or(true);
            let visible = n.get("visible").and_then(|b| b.as_bool()).unwrap_or(true);

            if !name.is_empty() || role.is_some() {
                flt_lines.push(format!(
                    "- {} \"{}\" [ref={}]",
                    role.as_deref().unwrap_or("node"),
                    name,
                    reference
                ));
            }

            if !base.elements.iter().any(|e| e.reference == reference) {
                base.elements.push(Element {
                    reference,
                    kind: "flt-semantics".into(),
                    role,
                    name,
                    value: None,
                    placeholder: None,
                    input_type: None,
                    href: None,
                    selector: None,
                    state: None,
                    bounds,
                    enabled,
                    visible,
                });
            }
        }
    }

    if !flt_lines.is_empty() {
        let header = format!(
            "Flutter ({renderer}, semantics={semantics_enabled})\n{}",
            flt_lines.join("\n")
        );
        base.a11y_tree = Some(match base.a11y_tree.take() {
            Some(existing) if !existing.trim().is_empty() => format!("{existing}\n{header}"),
            _ => header,
        });
    }

    let mut meta = match base.build.take() {
        Some(Value::Object(m)) => m,
        _ => serde_json::Map::new(),
    };
    meta.insert("framework".into(), json!("flutter-web"));
    meta.insert("renderer".into(), json!(renderer));
    meta.insert("semantics_enabled".into(), json!(semantics_enabled));
    base.build = Some(Value::Object(meta));

    (true, semantics_enabled, base)
}

#[async_trait]
impl SurfaceDriver for FlutterWebDriver {
    fn name(&self) -> &'static str {
        "flutter-web"
    }

    async fn capabilities(&self) -> Capabilities {
        let mut caps = match &self.backend {
            InnerBackend::Playwright(p) => p.capabilities().await,
            InnerBackend::Cdp(c) => c.capabilities().await,
            InnerBackend::None => Capabilities {
                can_navigate: true,
                can_snapshot: true,
                can_screenshot: true,
                can_click: true,
                can_fill: true,
                can_type: true,
                can_select: false,
                can_press: true,
                can_evaluate: true,
                can_wait: true,
                ..Capabilities::default()
            },
        };
        if !caps.extra_tools.iter().any(|t| t == "flutter_semantics") {
            caps.extra_tools.push("flutter_semantics".into());
        }
        caps
    }

    async fn open(&mut self, session: SessionSpec) -> Result<(), DriverError> {
        if !matches!(self.backend, InnerBackend::None) {
            return Ok(());
        }

        let has_pw = which::which("mcp-server-playwright").is_ok() || which::which("npx").is_ok();
        if has_pw {
            let mut pw = Box::new(PlaywrightMcpDriver::new());
            if pw.open(session.clone()).await.is_ok() {
                self.backend = InnerBackend::Playwright(pw);
                self.activate_flutter_semantics().await;
                return Ok(());
            }
        }

        let mut cdp = Box::new(CdpDriver::new());
        cdp.open(session).await?;
        self.backend = InnerBackend::Cdp(cdp);
        self.activate_flutter_semantics().await;
        Ok(())
    }

    async fn snapshot(&mut self) -> Result<Snapshot, DriverError> {
        let base = self.inner_snapshot().await?;
        Ok(self.enrich_snapshot(base).await)
    }

    async fn act(&mut self, action: DriverAction) -> Result<ActResult, DriverError> {
        let is_nav = matches!(
            action,
            DriverAction::Navigate { .. }
                | DriverAction::Reload
                | DriverAction::Back
                | DriverAction::Forward
        );
        let mut res = self.inner_act(action).await?;
        if is_nav {
            self.activate_flutter_semantics().await;
            if let Ok(snap) = self.snapshot().await {
                res.snapshot = Some(snap);
            }
        } else if let Some(snap) = res.snapshot.take() {
            res.snapshot = Some(self.enrich_snapshot(snap).await);
        }
        Ok(res)
    }

    async fn close(&mut self) -> Result<(), DriverError> {
        match std::mem::replace(&mut self.backend, InnerBackend::None) {
            InnerBackend::Playwright(mut p) => p.close().await,
            InnerBackend::Cdp(mut c) => c.close().await,
            InnerBackend::None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty_snap() -> Snapshot {
        Snapshot {
            url: "http://127.0.0.1:4000/#/checkout".into(),
            title: "Flutter App".into(),
            text_digest: String::new(),
            elements: vec![],
            a11y_tree: None,
            console_errors: vec![],
            failed_requests: vec![],
            build: None,
            head: None,
        }
    }

    #[test]
    fn enriches_flutter_canvaskit_semantics_tree() {
        let sem = json!({
            "is_flutter": true,
            "renderer": "canvaskit",
            "semantics_enabled": true,
            "nodes": [
                {
                    "ref": "flt0",
                    "role": "button",
                    "name": "Pay now",
                    "enabled": true,
                    "visible": true,
                    "bounds": { "x": 100.0, "y": 420.0, "width": 160.0, "height": 48.0 }
                },
                {
                    "ref": "flt1",
                    "role": "textbox",
                    "name": "Promo code",
                    "enabled": true,
                    "visible": true
                }
            ]
        });
        let (detected, enabled, snap) = merge_flutter_semantics(empty_snap(), &sem);
        assert!(detected);
        assert!(enabled);
        assert_eq!(snap.elements.len(), 2);
        assert_eq!(snap.elements[0].kind, "flt-semantics");
        assert_eq!(snap.elements[0].name, "Pay now");
        assert_eq!(snap.build.as_ref().unwrap()["renderer"], "canvaskit");
        assert!(snap.a11y_tree.as_deref().unwrap().contains("Pay now"));
    }

    #[test]
    fn leaves_non_flutter_snapshot_unchanged() {
        let sem = json!({ "is_flutter": false, "nodes": [] });
        let (detected, enabled, snap) = merge_flutter_semantics(empty_snap(), &sem);
        assert!(!detected);
        assert!(!enabled);
        assert!(snap.elements.is_empty());
        assert!(snap.build.is_none());
    }
}
