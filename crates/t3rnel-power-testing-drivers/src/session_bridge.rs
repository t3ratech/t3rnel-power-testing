//! SessionBridgeDriver: T3rnel Browser extension via `mcp-session-bridge` MCP.

use crate::mcp::{McpClient, McpTool, ToolResult};
use crate::traits::*;
use async_trait::async_trait;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use tracing::debug;

/// Started through npx when `mcp-session-bridge` is not on PATH and this version is installed.
pub const SESSION_BRIDGE_PKG: &str = "@t3ratech/mcp-session-bridge@1.5.1";

/// Session-bus address given to bridge-launched browsers: one that never connects.
pub const NO_SESSION_BUS: &str = "unix:path=/nonexistent/t3pt-no-session-bus";

#[derive(Debug, Clone)]
pub struct BridgeSpec {
    pub command: Vec<String>,
    pub cwd: Option<String>,
    pub env: BTreeMap<String, String>,
}

impl BridgeSpec {
    pub fn with_command(command: Vec<String>) -> Self {
        Self {
            command,
            cwd: None,
            env: Default::default(),
        }
    }
}

impl Default for BridgeSpec {
    fn default() -> Self {
        if let Ok(bin) = which::which("mcp-session-bridge") {
            return Self {
                command: vec![bin.to_string_lossy().into_owned()],
                cwd: None,
                env: Default::default(),
            };
        }
        Self {
            command: vec![
                "npx".into(),
                "--no-install".into(),
                SESSION_BRIDGE_PKG.into(),
            ],
            cwd: None,
            env: Default::default(),
        }
    }
}

mod tool_names {
    pub const NAVIGATE: &str = "session_navigate";
    pub const SNAPSHOT: &str = "session_snapshot";
    pub const CLICK: &str = "session_click";
    pub const FILL: &str = "session_fill";
    pub const TYPE: &str = "session_type";
    pub const SELECT: &str = "session_select";
    pub const PRESS: &str = "session_press";
    pub const EVALUATE: &str = "session_evaluate";
    pub const SCREENSHOT: &str = "session_screenshot";
    pub const WAIT: &str = "session_wait";
    pub const HEALTH: &str = "session_health";
    pub const VAULT_LOGIN: &str = "session_vault_login";
}

/// What a person reads on the page that is not a control: headings, status and error messages
/// (toasts, "Subscribed", "Nothing matches"), and what the browser says about a refused field. Flutter gives
/// its field errors and snack bars no role at all, so there every plain text is read.
const HEADINGS_JS: &str = "(() => { const vis = e => e.getClientRects().length > 0; \
  const text = e => (e.innerText || '').replace(/\\s+/g, ' ').trim().slice(0, 200); \
  const all = q => { try { return [...document.querySelectorAll(q)].filter(vis); } catch (e) { return []; } }; \
  const heads = all('h1,h2,h3').slice(0, 12).map(h => [h.tagName.toLowerCase(), text(h)]); \
  const said = all('[role=status],[role=alert],[aria-live=polite],[aria-live=assertive]') \
    .filter((e, i, a) => !a.some(o => o !== e && o.contains(e))).map(e => ['message', text(e)]); \
  const refused = all('input:user-invalid,select:user-invalid,textarea:user-invalid').map(e => ['message', e.validationMessage || '']); \
  const described = all('[aria-invalid=true]').flatMap(e => ((e.getAttribute('aria-errormessage') || '') + ' ' + (e.getAttribute('aria-describedby') || '')).split(' ').filter(Boolean)) \
    .map(id => document.getElementById(id)).filter(e => e && vis(e)).map(e => ['message', text(e)]); \
  const plain = all('flt-semantics-host flt-semantics:not([role])').filter(e => !e.querySelector('flt-semantics') && !e.closest('h1,h2,h3,'+['button','link','tab','checkbox','radio','switch','menuitem','option','status','alert'].map(r => `[role=${r}]`).join())).map(e => ['text', text(e)]); \
  return JSON.stringify([...heads, ...[...said, ...refused, ...described].filter(m => m[1]).slice(0, 8), ...plain.filter(m => m[1]).slice(0, 40)].filter(h => h[1])); })()";

/// Windows the page opened beside its own (a sign-in or payment window), which its own snapshot cannot show.
/// The address goes without its query, which can carry sign-in codes.
fn other_windows(tabs: &Value, own: i64) -> Vec<Element> {
    let list = tabs.as_array().or_else(|| tabs.get("tabs").and_then(Value::as_array));
    list.into_iter()
        .flatten()
        .filter(|t| t.get("id").and_then(Value::as_i64).is_some_and(|id| id != own))
        .filter_map(|t| t.get("url").and_then(Value::as_str))
        .filter(|url| !is_blank_tab_url(url))
        .take(4)
        .enumerate()
        .map(|(i, url)| {
            let name = format!("Another window is open: {}", url.split(['?', '#']).next().unwrap_or_default());
            text_element(format!("w{i}"), "status", "message".into(), name)
        })
        .collect()
}

/// Something to read on the page, as opposed to something to operate.
fn text_element(reference: String, role: &str, kind: String, name: String) -> Element {
    Element {
        reference,
        role: Some(role.into()),
        kind,
        name,
        value: None,
        placeholder: None,
        input_type: None,
        href: None,
        selector: None,
        state: None,
        bounds: None,
        enabled: true,
        visible: true,
    }
}

/// Heading and message elements from what `HEADINGS_JS` returned, bare or wrapped as `{"result": "..."}`.
fn heading_elements(res: &ToolResult) -> Vec<Element> {
    let text = res
        .json()
        .and_then(|v| v.get("result").and_then(Value::as_str).map(String::from))
        .unwrap_or_else(|| res.text.clone());
    let pairs: Vec<(String, String)> = serde_json::from_str(&text).unwrap_or_default();
    pairs
        .into_iter()
        .enumerate()
        .map(|(i, (tag, name))| {
            let role = match tag.as_str() { "message" => "status", "text" => "text", _ => "heading" };
            text_element(format!("h{i}"), role, tag, name)
        })
        .collect()
}

/// One element of a bridge snapshot. The extension sends `tag`, `text` (textContent, so empty
/// for icons and inputs, and every option for a select) and `label` (the accessible name); the
/// standalone browser sends `tag` and `text`.
fn parse_element(i: usize, e: &Value) -> Element {
    let field = |k: &str| e.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    let tag = field("tag").unwrap_or("");
    let is_button_input =
        tag == "input" && matches!(field("inputType"), Some("submit" | "button" | "reset" | "image"));
    let name = if is_button_input {
        field("label").or_else(|| field("value"))
    } else if matches!(tag, "input" | "textarea" | "select") {
        field("name").or_else(|| field("label"))
    } else {
        field("name").or_else(|| field("text")).or_else(|| field("label"))
    };
    let kind = if is_button_input {
        "button"
    } else {
        field("type").or_else(|| field("kind")).or_else(|| field("tag")).unwrap_or("element")
    };
    let role = if is_button_input { Some("button") } else { field("role") };
    let owned = |k: &str| e.get(k).and_then(Value::as_str).map(String::from);
    Element {
        reference: owned("ref").or_else(|| owned("reference")).unwrap_or_else(|| format!("e{i}")),
        kind: kind.to_string(),
        role: role.map(String::from),
        name: name.unwrap_or("").to_string(),
        value: owned("value"),
        placeholder: owned("placeholder").filter(|p| !p.is_empty()),
        input_type: owned("inputType").or_else(|| owned("input_type")),
        href: owned("href"),
        selector: owned("selector"),
        state: owned("state"),
        bounds: e.get("bounds").and_then(|b| serde_json::from_value(b.clone()).ok()),
        enabled: e.get("enabled").and_then(Value::as_bool).unwrap_or_else(|| {
            !e.get("disabled").and_then(Value::as_bool).unwrap_or(false)
        }),
        visible: e.get("visible").and_then(Value::as_bool).unwrap_or(true),
    }
}

pub struct SessionBridgeDriver {
    client: Option<McpClient>,
    spec: BridgeSpec,
    session: Option<SessionSpec>,
    tools: Vec<McpTool>,
    last_elements: Vec<Element>,
    last_url: String,
    console_errors: Vec<String>,
    failed_requests: Vec<FailedRequest>,
    /// Tab this driver owns. Once set, every tool call that accepts `tabId`
    /// is pinned to it so automation never lands on the user's active tab.
    tab_id: Option<i64>,
    /// A throwaway incognito profile this bridge created; removed on close.
    ephemeral_profile: Option<std::path::PathBuf>,
    /// The browser profile this bridge launched with; its browser is killed on close.
    profile_dir: Option<String>,
    /// The bridge launched its own browser (not the user's, through the extension).
    standalone: bool,
}


/// A named (relative) profile lives under `$T3PT_HOME/profiles` (default
/// `~/.t3pt/profiles`), never in whatever directory the worker started in.
/// Canvas-rendered web apps (Flutter web) keep their DOM and accessibility tree empty
/// until the semantics placeholder ("Enable accessibility") is activated, which is what
/// a screen-reader user does first. Idempotent: the placeholder is gone once enabled.
/// On a Flutter page the placeholder appears a few seconds after navigation (measured
/// 3.3 s on a live app), so the script waits for it, up to 10 s, and only there.
pub const ENABLE_CANVAS_SEMANTICS_JS: &str = "(async () => { \
    const flutter = !!(window._flutter || document.querySelector('script[src*=\"flutter\"], flutter-view, flt-glass-pane')); \
    if (!flutter) return 'none'; \
    for (let i = 0; i < 40; i++) { \
      const p = document.querySelector('flt-semantics-placeholder'); \
      if (p) { p.click(); return 'enabled'; } \
      if (document.querySelector('flt-semantics')) return 'already'; \
      await new Promise(r => setTimeout(r, 250)); \
    } \
    return 'timeout'; })()";

/// Whether the semantics script reports that it just switched semantics on.
pub fn canvas_semantics_just_enabled(result_text: &str) -> bool {
    result_text.contains("enabled")
}

pub fn resolve_profile_dir(profile: &str) -> String {
    let p = std::path::Path::new(profile);
    if profile.is_empty() || p.is_absolute() {
        return profile.to_string();
    }
    profiles_root().join(p).to_string_lossy().into_owned()
}

/// Where relative browser profiles live: `$T3PT_HOME/profiles` or `~/.t3pt/profiles`.
pub fn profiles_root() -> std::path::PathBuf {
    let home = std::env::var("T3PT_HOME").ok().filter(|h| !h.is_empty()).unwrap_or_else(|| {
        format!("{}/.t3pt", std::env::var("HOME").unwrap_or_else(|_| "/tmp".into()))
    });
    std::path::Path::new(&home).join("profiles")
}

/// The engine pid baked into a per-bridge profile name (`…-b{pid}-{hex}`).
pub fn profile_owner_pid(name: &str) -> Option<u32> {
    if !name.starts_with("t3pt-incognito-") {
        return None;
    }
    let (rest, hex) = name.rsplit_once('-')?;
    if hex.len() != 8 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    rest.rsplit_once("-b")?.1.parse().ok()
}

/// Remove per-bridge profiles whose engine process is gone. A killed engine never
/// runs `close()`, so its throwaway browser profiles (hundreds of MB each) stay.
/// Returns how many were removed.
pub fn sweep_orphaned_profiles(root: &std::path::Path, alive: impl Fn(u32) -> bool) -> usize {
    let Ok(entries) = std::fs::read_dir(root) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(pid) = name.to_str().and_then(profile_owner_pid) else {
            continue;
        };
        if !alive(pid) && std::fs::remove_dir_all(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// `sweep_orphaned_profiles` on the engine profile root, using `/proc` for
/// liveness; a no-op where `/proc` does not exist. Browsers still running on an
/// orphaned profile are closed first, or they would outlive their engine forever.
pub fn sweep_orphaned_profiles_now() -> usize {
    if !std::path::Path::new("/proc/self").exists() {
        return 0;
    }
    let alive = |pid: u32| std::path::Path::new(&format!("/proc/{pid}")).exists();
    let root = profiles_root();
    if let Ok(entries) = std::fs::read_dir(&root) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if profile_owner_pid(&name).is_some_and(|pid| !alive(pid)) {
                stop_browsers_using_profile(&entry.path().to_string_lossy(), BROWSER_CLOSE_LIMIT);
            }
        }
    }
    sweep_orphaned_profiles(&root, alive)
}

/// A tab that shows nothing yet: the one a fresh browser opens with.
pub fn is_blank_tab_url(url: &str) -> bool {
    matches!(url, "" | "about:blank" | "chrome://newtab/" | "chrome://new-tab-page/")
}

/// Pids whose command line carries `--user-data-dir=<profile>`, read from a
/// `/proc`-shaped directory.
pub fn browser_pids_for_profile(proc_root: &std::path::Path, profile: &str) -> Vec<u32> {
    let flag = format!("--user-data-dir={profile}");
    let Ok(entries) = std::fs::read_dir(proc_root) else {
        return vec![];
    };
    entries
        .flatten()
        .filter_map(|e| {
            let pid: u32 = e.file_name().to_str()?.parse().ok()?;
            let cmdline = std::fs::read(e.path().join("cmdline")).ok()?;
            cmdline
                .split(|b| *b == 0)
                .any(|arg| arg == flag.as_bytes())
                .then_some(pid)
        })
        .collect()
}

/// How long a browser may take to close by itself before it is ended by force.
const BROWSER_CLOSE_LIMIT: std::time::Duration = std::time::Duration::from_secs(5);

/// Asks every browser using `profile` to close, and ends the ones that have not after
/// `limit`: a browser that hangs while closing would hold its memory for good. Blocks
/// until none is left. Returns how many there were.
fn stop_browsers_using_profile(profile: &str, limit: std::time::Duration) -> usize {
    if profile.is_empty() || !std::path::Path::new("/proc/self").exists() {
        return 0;
    }
    let running = || browser_pids_for_profile(std::path::Path::new("/proc"), profile);
    let signal = |name: &str, pids: &[u32]| {
        for pid in pids {
            let _ = std::process::Command::new("kill")
                .args([name, &pid.to_string()])
                .stderr(std::process::Stdio::null())
                .status();
        }
    };
    let first = running();
    signal("-TERM", &first);
    let asked = std::time::Instant::now();
    loop {
        let left = running();
        if left.is_empty() || asked.elapsed() > limit * 2 + BROWSER_CLOSE_LIMIT {
            return first.len();
        }
        if asked.elapsed() >= limit {
            signal("-KILL", &left);
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// Chrome refuses to share one user-data directory between instances, so each bridge
/// gets its own copy of an incognito (throwaway) profile; named profiles are shared.
pub fn per_bridge_profile(resolved: &str) -> String {
    let path = std::path::Path::new(resolved);
    let is_incognito = path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with("t3pt-incognito-"));
    if !is_incognito {
        return resolved.to_string();
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    format!("{}-b{}-{:08x}", resolved, std::process::id(), nanos)
}

pub(crate) fn is_ephemeral_profile(path: &str) -> bool {
    std::path::Path::new(path)
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with("t3pt-incognito-") && n.contains("-b"))
}

impl SessionBridgeDriver {
    pub fn new(spec: BridgeSpec) -> Self {
        Self {
            client: None,
            spec,
            session: None,
            tools: vec![],
            last_elements: vec![],
            last_url: String::new(),
            console_errors: vec![],
            failed_requests: vec![],
            tab_id: None,
            ephemeral_profile: None,
            profile_dir: None,
            standalone: false,
        }
    }

    fn bridge_env(&self, session: &SessionSpec) -> Vec<(String, String)> {
        let mut env: BTreeMap<String, String> = BTreeMap::new();
        env.insert("T3RNEL_SESSION_MODE".into(), "standalone".into());
        env.insert("T3RNEL_SESSION_PROFILE".into(), resolve_profile_dir(&session.profile));
        env.insert(
            "T3RNEL_SESSION_TOOLS".into(),
            "core,network,test,vault".into(),
        );
        env.insert(
            "T3RNEL_SESSION_HEADLESS".into(),
            if session.headed { "0".into() } else { "1".into() },
        );
        // Chrome on a systemd desktop asks the session bus to move it into its own
        // `app-com.google.Chrome-<pid>.scope`. That takes the browser out of the
        // engine's memory-capped cgroup while the memory it already touched stays
        // charged there, so the cap neither bounds Chrome nor frees the engine.
        // With no reachable session bus, Chrome stays where the engine put it.
        env.insert("DBUS_SESSION_BUS_ADDRESS".into(), NO_SESSION_BUS.into());
        for k in [
            "T3RNEL_SESSION_BROWSER",
            "T3RNEL_SESSION_EXTENSION",
            "T3RNEL_SESSION_CDP_PORT",
            "DISPLAY",
        ] {
            if let Ok(v) = std::env::var(k) {
                env.insert(k.into(), v);
            }
        }
        env.extend(session.env.clone());
        env.extend(self.spec.env.clone());
        // Resolve last: the session and spec maps above may carry a relative name.
        if let Some(p) = env.get_mut("T3RNEL_SESSION_PROFILE") {
            *p = per_bridge_profile(&resolve_profile_dir(p));
        }
        env.into_iter().collect()
    }

    fn has_tool(&self, name: &str) -> bool {
        self.tools.iter().any(|t| t.name == name)
    }

    /// Whether the tool's advertised schema accepts a `tabId` argument. Both
    /// the standalone and extension tool lists mark unknown args as errors, so
    /// `tabId` is only injected where the schema declares it.
    fn accepts_tab_id(&self, tool: &str) -> bool {
        self.tools.iter().any(|t| {
            t.name == tool && t.input_schema.pointer("/properties/tabId").is_some()
        })
    }

    async fn call(&self, tool: &str, args: Value) -> Result<ToolResult, DriverError> {
        let client = self.client.as_ref().ok_or(DriverError::Closed)?;
        let mut args = args;
        if let (Some(tab_id), Value::Object(map)) = (self.tab_id, &mut args) {
            if !map.contains_key("tabId") && self.accepts_tab_id(tool) {
                map.insert("tabId".into(), json!(tab_id));
            }
        }
        client.call_tool(tool, args).await.map_err(DriverError::from)
    }

    /// Snapshot of the current tab after switching on canvas-app semantics, so a
    /// Flutter web page is seen through its real accessibility tree, not as an empty shell.
    /// Waits for the page to stop redrawing. Best effort: a navigation that replaces the document
    /// while we wait ends the script, so ask twice.
    async fn settle(&self) {
        if !self.has_tool(tool_names::EVALUATE) {
            return;
        }
        for _ in 0..2 {
            let call = self.call(tool_names::EVALUATE, json!({ "code": crate::traits::SETTLE_JS }));
            if call.await.is_ok_and(|r| r.require_ok().is_ok()) {
                break;
            }
        }
    }

    async fn snapshot_call(&self) -> Result<ToolResult, DriverError> {
        if self.has_tool(tool_names::EVALUATE) {
            if let Ok(r) = self
                .call(tool_names::EVALUATE, json!({ "code": ENABLE_CANVAS_SEMANTICS_JS }))
                .await
            {
                if canvas_semantics_just_enabled(&r.text) {
                    // The semantics tree is built on the next frames.
                    tokio::time::sleep(std::time::Duration::from_millis(600)).await;
                }
            }
        }
        // The extension answers with compact text unless asked for the structured form.
        self.call(tool_names::SNAPSHOT, json!({"format": "json"})).await
    }

    /// The parsed snapshot plus the page's real headings and messages, which the bridge's
    /// list of interactive elements leaves out.
    async fn page_snapshot(&mut self, res: ToolResult, url: String) -> Snapshot {
        let mut snap = self.parse_snapshot(res, url);
        if self.has_tool(tool_names::EVALUATE) {
            if let Ok(r) = self.call(tool_names::EVALUATE, json!({ "code": HEADINGS_JS })).await {
                snap.elements.extend(heading_elements(&r));
            }
            if let Ok(r) = self.call(tool_names::EVALUATE, json!({ "code": PAGE_HEAD_JS })).await {
                snap.head = PageHead::from_tool_text(&r.text);
            }
        }
        // Only in our own browser: beside a person's tabs this would read theirs.
        if let Some(own) = self.tab_id.filter(|_| self.standalone && self.has_tool("session_list_tabs")) {
            if let Ok(r) = self.call("session_list_tabs", json!({})).await {
                snap.elements.extend(other_windows(&r.json().unwrap_or(Value::Null), own));
            }
        }
        snap
    }

    fn parse_snapshot(&mut self, res: ToolResult, url: String) -> Snapshot {
        let v = res.json().unwrap_or(Value::Null);
        let mut elements = Vec::new();
        if let Some(arr) = v.get("elements").and_then(|e| e.as_array()) {
            for (i, e) in arr.iter().enumerate() {
                elements.push(parse_element(i, e));
            }
        }
        self.last_elements = elements.clone();
        let title = v
            .get("title")
            .and_then(|t| t.as_str())
            .unwrap_or("")
            .to_string();
        let text_digest = v
            .get("text")
            .or_else(|| v.get("textDigest"))
            .or_else(|| v.get("digest"))
            .and_then(|t| t.as_str())
            .unwrap_or("")
            .chars()
            .take(4000)
            .collect();
        Snapshot {
            url,
            title,
            text_digest,
            elements,
            a11y_tree: v
                .get("a11yTree")
                .or_else(|| v.get("accessibilityTree"))
                .map(|t| t.to_string()),
            console_errors: std::mem::take(&mut self.console_errors),
            failed_requests: std::mem::take(&mut self.failed_requests),
            build: v.get("build").cloned(),
            head: None,
        }
    }

    /// Build the element-addressing args for a snapshot reference. Prefers the
    /// element's CSS `selector`: the extension validates arguments *before* the
    /// bridge translates `ref` handles, so `ref` is rejected there while
    /// `selector` works in both standalone and extension modes.
    fn element_args(&self, reference: &str) -> Value {
        // `css=<selector>`: an element the engine located itself (a page script tagged it),
        // clicked with real input; Flutter ignores script-dispatched clicks.
        if let Some(sel) = reference.strip_prefix("css=").filter(|s| !s.trim().is_empty()) {
            return json!({"selector": sel.trim()});
        }
        let clean = reference.trim_start_matches('@');
        if let Some(el) = self.last_elements.iter().find(|e| {
            e.reference.trim_start_matches('@') == clean
        }) {
            if let Some(sel) = el.selector.as_deref().filter(|s| !s.is_empty()) {
                return json!({"selector": sel});
            }
        }
        json!({"ref": clean})
    }

    /// Acquire this driver's dedicated tab: reuse the recorded tab when it
    /// still exists and is on an in-scope page (preserving user assistance),
    /// otherwise open a new one. Never touches the user's active tab.
    async fn ensure_tab(&mut self, start_url: &str) {
        if let Some(key) = self.session.as_ref().and_then(|s| s.tab_key.clone()) {
            if let Some(record) = tab_record(&key) {
                if let Some((tab_id, url)) = self.verify_tab(record.tab_id, start_url).await {
                    debug!("reusing recorded tab {} for {}", tab_id, key);
                    self.tab_id = Some(tab_id);
                    self.last_url = url;
                    return;
                }
            }
        }
        self.open_new_tab(start_url).await;
    }

    /// Check the recorded tab is still open and its URL is still inside the
    /// surface's scope. Returns (tab_id, current_url) when reusable.
    async fn verify_tab(&self, tab_id: i64, start_url: &str) -> Option<(i64, String)> {
        if !self.has_tool("session_list_tabs") {
            return None;
        }
        let res = self.call("session_list_tabs", json!({})).await.ok()?;
        let v = res.json()?;
        let tabs = v
            .as_array()
            .or_else(|| v.get("tabs").and_then(|t| t.as_array()))?;
        for t in tabs {
            let Some(id) = t.get("id").and_then(|i| i.as_i64()) else {
                continue;
            };
            if id != tab_id {
                continue;
            }
            let url = t.get("url").and_then(|u| u.as_str()).unwrap_or("");
            if url_in_scope(url, start_url) {
                return Some((tab_id, url.to_string()));
            }
            return None;
        }
        None
    }

    /// Open a dedicated new tab for `start_url` and record its id. Falls back
    /// to a plain navigate (active tab) only when the bridge does not advertise
    /// `newTab`.
    async fn open_new_tab(&mut self, start_url: &str) {
        // Our own browser starts with one blank tab: use it rather than leave it open
        // beside a second one. (With the extension, a new tab keeps the user's own.)
        if self.standalone {
            if let Some(id) = self.blank_tab().await {
                if self
                    .call(tool_names::NAVIGATE, json!({"url": start_url, "tabId": id}))
                    .await
                    .is_ok()
                {
                    self.tab_id = Some(id);
                    if let Some(key) = self.session.as_ref().and_then(|s| s.tab_key.clone()) {
                        save_tab_record(&key, id, start_url);
                    }
                    return;
                }
            }
        }
        let schema_has_new_tab = self.tools.iter().any(|t| {
            t.name == tool_names::NAVIGATE
                && t.input_schema.pointer("/properties/newTab").is_some()
        });
        let mut args = json!({"url": start_url});
        if schema_has_new_tab {
            args["newTab"] = json!(true);
        }
        let before = self.tab_ids().await;
        match self.call(tool_names::NAVIGATE, args).await {
            Ok(res) => {
                if let Some(id) = extract_tab_id(&res) {
                    self.tab_id = Some(id);
                } else if let Some(id) = self.new_tab_since(&before, start_url).await {
                    self.tab_id = Some(id);
                }
            }
            Err(e) => {
                debug!("newTab navigate failed ({}); retrying plain navigate", e);
                let _ = self
                    .call(tool_names::NAVIGATE, json!({"url": start_url}))
                    .await;
            }
        }
        if let (Some(tab_id), Some(key)) = (
            self.tab_id,
            self.session.as_ref().and_then(|s| s.tab_key.clone()),
        ) {
            save_tab_record(&key, tab_id, start_url);
        }
    }

    async fn blank_tab(&self) -> Option<i64> {
        let res = self.call("session_list_tabs", json!({})).await.ok()?;
        let v = res.json()?;
        let tabs = v.as_array().or_else(|| v.get("tabs").and_then(|t| t.as_array()))?;
        tabs.iter().find_map(|t| {
            let url = t.get("url").and_then(|u| u.as_str()).unwrap_or("");
            is_blank_tab_url(url).then(|| t.get("id").and_then(|i| i.as_i64())).flatten()
        })
    }

    async fn tab_ids(&self) -> Vec<i64> {
        let Ok(res) = self.call("session_list_tabs", json!({})).await else {
            return vec![];
        };
        let Some(v) = res.json() else { return vec![] };
        let tabs = v
            .as_array()
            .or_else(|| v.get("tabs").and_then(|t| t.as_array()));
        tabs.map(|arr| {
            arr.iter()
                .filter_map(|t| t.get("id").and_then(|i| i.as_i64()))
                .collect()
        })
        .unwrap_or_default()
    }

    /// Identify the tab `session_navigate {newTab}` just created by diffing
    /// the tab list. Driver opens are sequential per surface, so at most one
    /// new id appears; when several do, prefer an exact/prefix URL match.
    async fn new_tab_since(&self, before: &[i64], start_url: &str) -> Option<i64> {
        if !self.has_tool("session_list_tabs") {
            return None;
        }
        let res = self.call("session_list_tabs", json!({})).await.ok()?;
        let v = res.json()?;
        let tabs = v
            .as_array()
            .or_else(|| v.get("tabs").and_then(|t| t.as_array()))?;
        let mut fresh: Vec<(i64, String)> = tabs
            .iter()
            .filter_map(|t| {
                let id = t.get("id").and_then(|i| i.as_i64())?;
                if before.contains(&id) {
                    return None;
                }
                let url = t.get("url").and_then(|u| u.as_str()).unwrap_or("").to_string();
                Some((id, url))
            })
            .collect();
        if fresh.is_empty() {
            return None;
        }
        if let Some((id, _)) = fresh.iter().find(|(_, u)| url_in_scope(u, start_url)) {
            return Some(*id);
        }
        (fresh.len() == 1).then(|| fresh.remove(0).0)
    }
}

/// Pull a tab id out of a `session_navigate` response. The extension returns
/// the created tab object ({id, url, ...}); the standalone browser returns
/// only {navigated, newTab}.
fn extract_tab_id(res: &ToolResult) -> Option<i64> {
    let v = res.json()?;
    for path in ["tabId", "id", "tab/id", "tab/tabId", "tabId/id"] {
        let mut cur = &v;
        let mut ok = true;
        for seg in path.split('/') {
            match cur.get(seg) {
                Some(next) => cur = next,
                None => {
                    ok = false;
                    break;
                }
            }
        }
        if ok {
            if let Some(i) = cur.as_i64() {
                return Some(i);
            }
            if let Some(i) = cur.as_u64() {
                return i64::try_from(i).ok();
            }
        }
    }
    None
}

/// Whether `tab_url` is still inside `base_url`'s scope: same origin, and the
/// path stays under the base path (a base of "/" covers the whole origin).
fn url_in_scope(tab_url: &str, base_url: &str) -> bool {
    let (Ok(tab), Ok(base)) = (url::Url::parse(tab_url), url::Url::parse(base_url)) else {
        return false;
    };
    if tab.origin() != base.origin() {
        return false;
    }
    let base_path = base.path().trim_matches('/');
    if base_path.is_empty() {
        return true;
    }
    let tp = tab.path().trim_start_matches('/');
    tp == base_path || tp.starts_with(&format!("{}/", base_path))
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct TabRecord {
    tab_id: i64,
    url: String,
}

fn tabs_state_path() -> std::path::PathBuf {
    t3rnel_power_testing_core::resolve_home_dir().join("browser-tabs.json")
}

fn load_tab_records() -> std::collections::BTreeMap<String, TabRecord> {
    std::fs::read_to_string(tabs_state_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn tab_record(key: &str) -> Option<TabRecord> {
    load_tab_records().remove(key)
}

fn save_tab_record(key: &str, tab_id: i64, url: &str) {
    let mut records = load_tab_records();
    records.insert(
        key.to_string(),
        TabRecord {
            tab_id,
            url: url.to_string(),
        },
    );
    if let Some(parent) = tabs_state_path().parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(s) = serde_json::to_string_pretty(&records) {
        let _ = std::fs::write(tabs_state_path(), s);
    }
}

/// Whether a call failed because the tab this driver owns no longer exists.
fn tab_is_gone(res: &ToolResult) -> bool {
    res.is_error && res.text.contains("No tab with id")
}

#[async_trait]
impl SurfaceDriver for SessionBridgeDriver {
    fn name(&self) -> &'static str {
        "t3rnel-session-bridge"
    }

    async fn capabilities(&self) -> Capabilities {
        let mut c = Capabilities::default();
        for t in &self.tools {
            let n = t.name.as_str();
            match n {
                n if n.contains("navigate") => c.can_navigate = true,
                n if n.contains("snapshot") => c.can_snapshot = true,
                n if n.contains("screenshot") => c.can_screenshot = true,
                n if n.contains("click") => c.can_click = true,
                n if n.contains("fill") => c.can_fill = true,
                n if n.contains("type") => c.can_type = true,
                n if n.contains("select") => c.can_select = true,
                n if n.contains("press") || n.contains("key") => c.can_press = true,
                n if n.contains("evaluate") || n.contains("exec") => c.can_evaluate = true,
                n if n.contains("wait") => c.can_wait = true,
                n if n.contains("record") => c.can_record = true,
                n if n.contains("network") => c.can_set_network = true,
                n if n.contains("geo") => c.can_set_geolocation = true,
                n if n.contains("header") => c.can_set_headers = true,
                n if n.contains("intercept") || n.contains("route") || n.contains("mock") => {
                    c.can_intercept = true
                }
                n if n.contains("vault") || n.contains("login") || n.contains("credential") => {
                    c.can_vault_login = true
                }
                _ => {}
            }
        }
        if self.has_tool(tool_names::NAVIGATE) {
            c.can_navigate = true;
        }
        if self.has_tool(tool_names::SNAPSHOT) {
            c.can_snapshot = true;
        }
        c.extra_tools = self
            .tools
            .iter()
            .map(|t| t.name.clone())
            .filter(|n| !n.starts_with("session_"))
            .collect();
        c
    }

    async fn open(&mut self, session: SessionSpec) -> Result<(), DriverError> {
        if self.client.is_some() {
            return Ok(());
        }
        let env_tuples = self.bridge_env(&session);
        self.ephemeral_profile = env_tuples
            .iter()
            .find(|(k, v)| k == "T3RNEL_SESSION_PROFILE" && is_ephemeral_profile(v))
            .map(|(_, v)| std::path::PathBuf::from(v));
        let env_value = |key: &str| env_tuples.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone());
        self.standalone = env_value("T3RNEL_SESSION_MODE").as_deref() == Some("standalone");
        self.profile_dir = env_value("T3RNEL_SESSION_PROFILE").filter(|_| self.standalone);
        let cmd = &self.spec.command;
        let (program, args) = cmd
            .split_first()
            .ok_or_else(|| DriverError::Unavailable("empty command".into()))?;
        let arg_refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();

        let client = McpClient::spawn(program, &arg_refs, &env_tuples)
            .await
            .map_err(|e| DriverError::Unavailable(format!("bridge spawn: {}", e)))?;
        self.tools = client.list_tools().await.map_err(DriverError::from)?;
        debug!("session bridge tools: {}", self.tools.len());

        if self.has_tool(tool_names::HEALTH) {
            let res = client
                .call_tool(tool_names::HEALTH, json!({}))
                .await
                .map_err(DriverError::from)?;
            res.require_ok().map_err(DriverError::from)?;
        }

        self.client = Some(client);
        self.session = Some(session.clone());

        if let Some(url) = &session.start_url {
            self.ensure_tab(url).await;
        }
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
        Ok(())
    }

    async fn snapshot(&mut self) -> Result<Snapshot, DriverError> {
        let res = self.snapshot_call().await?;
        res.require_ok().map_err(DriverError::from)?;
        let url = res
            .json()
            .and_then(|v| v.get("url").and_then(|u| u.as_str()).map(String::from))
            .unwrap_or_else(|| self.last_url.clone());
        Ok(self.page_snapshot(res, url).await)
    }

    async fn act(&mut self, action: DriverAction) -> Result<ActResult, DriverError> {
        let (tool, args) = self.map_action(&action)?;
        let mut res = self.call(&tool, args.clone()).await?;
        if let (DriverAction::Navigate { url }, true) = (&action, tab_is_gone(&res)) {
            // The browser restarted or someone closed the tab: carry on in a new one.
            self.tab_id = None;
            self.open_new_tab(url).await;
            res = self.call(&tool, args).await?;
        }
        res.require_ok().map_err(DriverError::from)?;

        let mut result = ActResult {
            ok: true,
            error: None,
            snapshot: None,
            screenshot_png: None,
            notes: vec![],
        };

        match action {
            DriverAction::Screenshot => {
                if let Some(png) = extract_image_bytes(&res) {
                    result.screenshot_png = Some(png);
                }
            }
            DriverAction::Navigate { ref url } => {
                self.last_url = url.clone();
                if self.has_tool(tool_names::SNAPSHOT) {
                    self.settle().await;
                    if let Ok(snap_res) = self.snapshot_call().await {
                        result.snapshot = Some(self.page_snapshot(snap_res, url.clone()).await);
                    }
                }
            }
            DriverAction::VaultLogin { .. } => {}
            // The script's value is the point of evaluating: return it, as the CDP and
            // Playwright drivers do. It was dropped, so every agent `evaluate` read nothing.
            DriverAction::Evaluate { .. } => {
                if !res.text.is_empty() {
                    result.notes.push(res.text.clone());
                }
            }
            _ => {
                if self.has_tool(tool_names::SNAPSHOT)
                    && matches!(
                        action,
                        DriverAction::Click { .. }
                            | DriverAction::ClickText { .. }
                            | DriverAction::Fill { .. }
                            | DriverAction::Select { .. }
                            | DriverAction::Press { .. }
                            | DriverAction::Back
                            | DriverAction::Forward
                            | DriverAction::Reload
                    )
                {
                    self.settle().await;
                    if let Ok(snap_res) = self.snapshot_call().await {
                        let url = snap_res
                            .json()
                            .and_then(|v| v.get("url").and_then(|u| u.as_str()).map(String::from))
                            .unwrap_or_else(|| self.last_url.clone());
                        result.snapshot = Some(self.page_snapshot(snap_res, url).await);
                    }
                }
            }
        }
        Ok(result)
    }

    async fn close(&mut self) -> Result<(), DriverError> {
        if let Some(c) = self.client.take() {
            c.shutdown().await;
        }
        self.tools.clear();
        // The bridge does not always take its browser down with it: a browser left
        // running is an orphan window and memory that nothing will ever close.
        if let Some(profile) = self.profile_dir.take() {
            let name = profile.clone();
            let stop = move || stop_browsers_using_profile(&name, BROWSER_CLOSE_LIMIT);
            let stopped = tokio::task::spawn_blocking(stop).await.unwrap_or(0);
            if stopped > 0 {
                debug!("closed {stopped} browser process(es) left by the bridge on {profile}");
            }
        }
        if let Some(dir) = self.ephemeral_profile.take() {
            let _ = tokio::fs::remove_dir_all(&dir).await;
        }
        Ok(())
    }
}

/// A task cut short (its time limit, a cancelled run) drops the driver without closing it.
/// Dropping kills the bridge, which then cannot stop its browser: do it here, or every such
/// task leaves a browser holding memory.
impl Drop for SessionBridgeDriver {
    fn drop(&mut self) {
        if let Some(profile) = self.profile_dir.take() {
            // Dropping must not wait, so the wait has its own thread.
            std::thread::spawn(move || stop_browsers_using_profile(&profile, BROWSER_CLOSE_LIMIT));
        }
    }
}

impl SessionBridgeDriver {
    fn map_action(&self, action: &DriverAction) -> Result<(String, Value), DriverError> {
        Ok(match action {
            DriverAction::Navigate { url } => (tool_names::NAVIGATE.into(), json!({"url": url})),
            DriverAction::Click { reference } => (
                tool_names::CLICK.into(),
                self.element_args(reference),
            ),
            DriverAction::ClickText { text } => {
                let needle = text.to_lowercase();
                let el = self
                    .last_elements
                    .iter()
                    .find(|e| e.name.to_lowercase().contains(&needle))
                    .ok_or_else(|| {
                        DriverError::Tool(format!("no element matching '{}'", text))
                    })?;
                (tool_names::CLICK.into(), self.element_args(&el.reference))
            }
            DriverAction::Fill { reference, value } => {
                let mut args = self.element_args(reference);
                args["value"] = json!(value);
                (tool_names::FILL.into(), args)
            }
            DriverAction::Type { reference, text } => match reference {
                Some(r) => {
                    let mut args = self.element_args(r);
                    args["text"] = json!(text);
                    (tool_names::TYPE.into(), args)
                }
                // The bridge's schema requires a target; `:focus` types where the
                // caret already is, which is what a reference-less type means.
                None => (tool_names::TYPE.into(), json!({"text": text, "selector": ":focus"})),
            },
            DriverAction::Select { reference, value } => {
                let mut args = self.element_args(reference);
                args["value"] = json!(value);
                (tool_names::SELECT.into(), args)
            }
            DriverAction::Press { key } => (tool_names::PRESS.into(), json!({"key": key})),
            DriverAction::Scroll { direction, amount } => {
                let delta = amount.unwrap_or(600) as i64;
                let (dx, dy) = match direction {
                    ScrollDir::Left => (-delta, 0),
                    ScrollDir::Right => (delta, 0),
                    ScrollDir::Up => (0, -delta),
                    ScrollDir::Down => (0, delta),
                };
                (
                    tool_names::EVALUATE.into(),
                    json!({
                        "code": format!("window.scrollBy({{left:{},top:{},behavior:'instant'}})", dx, dy)
                    }),
                )
            }
            DriverAction::WaitFor {
                description: _,
                timeout_ms,
            } => (
                tool_names::WAIT.into(),
                json!({"condition": "load", "timeoutMs": timeout_ms}),
            ),
            DriverAction::Evaluate { script } => {
                (tool_names::EVALUATE.into(), json!({"code": script}))
            }
            DriverAction::Screenshot => (tool_names::SCREENSHOT.into(), json!({})),
            DriverAction::Back => (tool_names::EVALUATE.into(), json!({"code": "history.back()"})),
            DriverAction::Forward => (
                tool_names::EVALUATE.into(),
                json!({"code": "history.forward()"}),
            ),
            DriverAction::Reload => (
                tool_names::EVALUATE.into(),
                json!({"code": "location.reload()"}),
            ),
            DriverAction::SetViewport {
                width,
                height,
                device_scale,
                mobile,
            } => {
                if self.has_tool("session_set_viewport") {
                    (
                        "session_set_viewport".into(),
                        json!({"width": width, "height": height, "deviceScaleFactor": device_scale, "mobile": mobile}),
                    )
                } else {
                    return Err(DriverError::Unsupported(
                        "viewport override requires session_set_viewport tool".into(),
                    ));
                }
            }
            DriverAction::SetLocale { locale } => {
                if self.has_tool("session_set_locale") {
                    ("session_set_locale".into(), json!({"locale": locale}))
                } else {
                    let loc_js = serde_json::to_string(locale).unwrap_or_else(|_| "\"en\"".into());
                    (
                        tool_names::EVALUATE.into(),
                        json!({"code": format!("document.documentElement.lang = {};", loc_js)}),
                    )
                }
            }
            DriverAction::SetTheme { theme } => {
                let theme_js = serde_json::to_string(theme).unwrap_or_else(|_| "\"light\"".into());
                (
                    tool_names::EVALUATE.into(),
                    json!({"code": format!("document.documentElement.setAttribute('data-theme', {});", theme_js)}),
                )
            }
            DriverAction::SetGeolocation { lat, lon } => {
                if self.has_tool("session_set_geolocation") {
                    (
                        "session_set_geolocation".into(),
                        json!({"latitude": lat, "longitude": lon}),
                    )
                } else {
                    return Err(DriverError::Unsupported(
                        "geolocation override requires session_set_geolocation".into(),
                    ));
                }
            }
            DriverAction::SetNetworkCondition { profile } => {
                if self.has_tool("session_set_network_condition") {
                    (
                        "session_set_network_condition".into(),
                        json!({"profile": profile}),
                    )
                } else {
                    return Err(DriverError::Unsupported(
                        "network condition emulation requires session_set_network_condition".into(),
                    ));
                }
            }
            DriverAction::SetExtraHeaders { headers } => {
                if self.has_tool("session_set_extra_headers") {
                    (
                        "session_set_extra_headers".into(),
                        json!({"headers": headers}),
                    )
                } else {
                    return Err(DriverError::Unsupported(
                        "extra headers require session_set_extra_headers".into(),
                    ));
                }
            }
            DriverAction::EmulateMedia { features } => {
                if self.has_tool("session_emulate_media") {
                    (
                        "session_emulate_media".into(),
                        json!({"features": features}),
                    )
                } else {
                    return Err(DriverError::Unsupported(
                        "media feature emulation requires session_emulate_media".into(),
                    ));
                }
            }
            DriverAction::SetCookie {
                name,
                value,
                domain,
                path,
            } => {
                if self.has_tool("session_set_cookie") {
                    let mut args = json!({"name": name, "value": value});
                    if let Some(d) = domain {
                        args["domain"] = json!(d);
                    }
                    if let Some(p) = path {
                        args["path"] = json!(p);
                    }
                    ("session_set_cookie".into(), args)
                } else {
                    let cookie_str = format!(
                        "{}={}; path={}; {}",
                        name,
                        value,
                        path.clone().unwrap_or_else(|| "/".into()),
                        domain.as_deref().map(|d| format!("domain={}", d)).unwrap_or_default()
                    );
                    let js_lit = serde_json::to_string(&cookie_str).unwrap_or_else(|_| "\"\"".into());
                    (
                        tool_names::EVALUATE.into(),
                        json!({"code": format!("document.cookie = {};", js_lit)}),
                    )
                }
            }
            DriverAction::ClearCookies => {
                if self.has_tool("session_clear_cookies") {
                    ("session_clear_cookies".into(), json!({"scope": "browser"}))
                } else {
                    (
                        tool_names::EVALUATE.into(),
                        json!({"code": "document.cookie.split(';').forEach(c=>{document.cookie=c.split('=')[0].trim()+'=;expires=Thu, 01 Jan 1970 00:00:00 GMT;path=/'});"}),
                    )
                }
            }
            DriverAction::VaultLogin { entry } => {
                if self.has_tool(tool_names::VAULT_LOGIN) {
                    (tool_names::VAULT_LOGIN.into(), json!({"entry": entry}))
                } else {
                    return Err(DriverError::Unsupported(
                        "vault login tool not exposed by bridge".into(),
                    ));
                }
            }
            DriverAction::Tap { .. }
            | DriverAction::Swipe { .. }
            | DriverAction::InputText { .. }
            | DriverAction::KeyEvent { .. } => {
                return Err(DriverError::Unsupported(
                    "device action on web driver".into(),
                ));
            }
        })
    }
}

pub(crate) fn extract_image_bytes(res: &ToolResult) -> Option<Vec<u8>> {
    if let Some(content) = res.raw.get("content").and_then(|c| c.as_array()) {
        for block in content {
            if block.get("type").and_then(|t| t.as_str()) == Some("image") {
                if let Some(data) = block.get("data").and_then(|d| d.as_str()) {
                    if let Ok(bytes) =
                        base64::Engine::decode(&base64::engine::general_purpose::STANDARD, data)
                    {
                        return Some(bytes);
                    }
                }
            }
        }
    }
    let v = res.json()?;
    for key in ["image", "screenshot", "data", "base64"] {
        if let Some(s) = v.get(key).and_then(|x| x.as_str()) {
            let b64 = s
                .strip_prefix("data:image/png;base64,")
                .or_else(|| s.strip_prefix("data:image/jpeg;base64,"))
                .unwrap_or(s);
            if let Ok(bytes) =
                base64::Engine::decode(&base64::engine::general_purpose::STANDARD, b64)
            {
                return Some(bytes);
            }
        }
    }
    None
}

pub async fn probe_bridge(spec: &BridgeSpec) -> Result<Vec<String>, String> {
    let env: Vec<(String, String)> = vec![
        ("T3RNEL_SESSION_MODE".into(), "standalone".into()),
        ("T3RNEL_SESSION_TOOL_PROFILE".into(), "core".into()),
    ];
    let (program, args) = spec.command.split_first().ok_or("empty command")?;
    let arg_refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    let client = McpClient::spawn(program, &arg_refs, &env)
        .await
        .map_err(|e| e.to_string())?;
    let tools = client.list_tools().await.map_err(|e| e.to_string())?;
    let names: Vec<String> = tools.into_iter().map(|t| t.name).collect();
    client.shutdown().await;
    Ok(names)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn driver_with_tools(names: &[&str]) -> SessionBridgeDriver {
        let mut d = SessionBridgeDriver::new(BridgeSpec::default());
        d.tools = names
            .iter()
            .map(|n| McpTool {
                name: n.to_string(),
                description: String::new(),
                input_schema: json!({"type":"object","properties":{"tabId":{"type":"integer"}}}),
            })
            .collect();
        d
    }

    fn parse(elements: Value) -> Vec<Element> {
        let text = json!({"url": "https://t.example/", "title": "Jobs", "elements": elements}).to_string();
        let res = ToolResult { text, is_error: false, raw: Value::Null };
        driver_with_tools(&[]).parse_snapshot(res, "https://t.example/".into()).elements
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn dropping_a_driver_without_closing_it_stops_its_browser() {
        let profile = format!("/tmp/t3pt-drop-test-{}", std::process::id());
        let mut browser = std::process::Command::new("sh")
            .args(["-c", "sleep 30; :", "sh", &format!("--user-data-dir={profile}")])
            .spawn()
            .expect("stand-in browser");
        let mut driver = SessionBridgeDriver::new(BridgeSpec::default());
        driver.profile_dir = Some(profile);
        drop(driver);
        for _ in 0..50 {
            if browser.try_wait().expect("wait").is_some() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let _ = browser.kill();
        panic!("the browser outlived its driver");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_browser_that_does_not_close_when_asked_is_ended() {
        use std::os::unix::process::ExitStatusExt;
        let profile = format!("/tmp/t3pt-stubborn-test-{}", std::process::id());
        let mut browser = std::process::Command::new("sh")
            .args(["-c", "trap '' TERM; echo ready; while :; do sleep 1; done", "sh"])
            .arg(format!("--user-data-dir={profile}"))
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("stand-in browser");
        // It must ignore the signal before it is sent.
        let mut ready = [0u8; 5];
        std::io::Read::read_exact(browser.stdout.as_mut().unwrap(), &mut ready).unwrap();
        assert_eq!(stop_browsers_using_profile(&profile, std::time::Duration::from_millis(300)), 1);
        let status = browser.try_wait().expect("wait");
        if status.is_none() {
            let _ = browser.kill();
        }
        assert_eq!(status.expect("the browser is still running").signal(), Some(9));
    }

    #[test]
    fn only_a_failed_call_about_a_missing_tab_means_the_tab_is_gone() {
        let res = |text: &str, is_error| ToolResult { text: text.into(), is_error, raw: Value::Null };
        assert!(tab_is_gone(&res("No tab with id: 1.", true)));
        assert!(!tab_is_gone(&res("page text: No tab with id: 1.", false)));
        assert!(!tab_is_gone(&res("net::ERR_NAME_NOT_RESOLVED", true)));
    }

    #[test]
    fn elements_are_named_by_their_accessible_label_not_by_an_empty_or_option_text() {
        // The extension's shape: `text` is always present (empty for icons and inputs, every
        // option glued together for a select) and `label` is the accessible name.
        let got = parse(json!([
            {"ref": "@e1", "tag": "button", "role": "button", "label": "Close", "text": ""},
            {"ref": "@e2", "tag": "input", "role": "textbox", "inputType": "search", "label": "Search", "text": ""},
            {"ref": "@e3", "tag": "select", "role": "combobox", "label": "Country", "text": "All Zimbabwe (2)"},
            {"ref": "@e4", "tag": "a", "role": "link", "label": "", "text": "Pricing"},
            {"ref": "@e5", "tag": "input", "role": "textbox", "inputType": "submit", "label": "", "text": "", "value": "Send"}
        ]));
        let names: Vec<&str> = got.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["Close", "Search", "Country", "Pricing", "Send"]);
        assert_eq!(got[4].kind, "button", "a submit input is a button, not an unlabelled field");
    }

    #[test]
    fn the_standalone_shape_keeps_each_elements_tag() {
        let got = parse(json!([{"ref": "@e1", "tag": "button", "text": "Save"}]));
        assert_eq!(got[0].state, None);
        assert_eq!((got[0].kind.as_str(), got[0].name.as_str()), ("button", "Save"));
        let got = parse(json!([{"ref": "@e1", "tag": "a", "text": "Jobs", "state": "expanded, opens a menu"},
                               {"ref": "@e2", "tag": "button", "text": "Send", "state": "disabled", "disabled": true}]));
        assert_eq!(got[0].state.as_deref(), Some("expanded, opens a menu"));
        assert!(got[0].enabled && !got[1].enabled);
    }

    /// A Google sign-in that opened its own window was reported as doing nothing.
    #[test]
    fn a_window_the_page_opened_is_named_without_its_query() {
        let tabs = json!({"tabs": [
            {"id": 1, "url": "https://app.test/login"},
            {"id": 2, "url": "https://accounts.test/authorize?code=abc"},
            {"id": 3, "url": "about:blank"},
        ]});
        let names: Vec<_> = other_windows(&tabs, 1).into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["Another window is open: https://accounts.test/authorize"]);
    }

    /// A Flutter form's errors were reported missing: Flutter gives them no role.
    #[test]
    fn a_flutter_error_without_a_role_reaches_the_snapshot_as_text() {
        let text = r#"[["h2","Sign in"],["text","Enter your password."]]"#.to_string();
        let got = heading_elements(&ToolResult { text, is_error: false, raw: Value::Null });
        assert_eq!((got[1].role.as_deref(), got[1].name.as_str()), (Some("text"), "Enter your password."));
    }

    /// A form's confirmation was reported missing because the snapshot never carried it.
    #[test]
    fn page_messages_reach_the_snapshot_as_status_text() {
        let text = r#"[["h1","Home"],["message","Subscribed to the newsletter"]]"#.to_string();
        let got = heading_elements(&ToolResult { text, is_error: false, raw: Value::Null });
        assert_eq!(got[0].role.as_deref(), Some("heading"));
        assert_eq!((got[1].role.as_deref(), got[1].name.as_str()), (Some("status"), "Subscribed to the newsletter"));
    }

    #[test]
    fn page_headings_are_read_from_either_evaluate_reply() {
        let bare = r#"[["h1","Sign In"],["h2","Help"]]"#;
        for text in [bare.to_string(), json!({ "result": bare }).to_string()] {
            let got = heading_elements(&ToolResult { text, is_error: false, raw: Value::Null });
            let seen: Vec<(&str, &str)> = got.iter().map(|e| (e.kind.as_str(), e.name.as_str())).collect();
            assert_eq!(seen, [("h1", "Sign In"), ("h2", "Help")]);
        }
    }

    #[test]
    fn url_in_scope_checks_origin_and_base_path() {
        let base = "https://example.com/app/";
        assert!(url_in_scope("https://example.com/app/dashboard", base));
        assert!(url_in_scope("https://example.com/app", base));
        assert!(!url_in_scope("https://example.com/other", base));
        assert!(!url_in_scope("https://example.com/apple", base));
        assert!(!url_in_scope("https://evil.com/app/x", base));
        assert!(!url_in_scope("http://example.com/app/x", base));
    }

    #[test]
    fn url_in_scope_root_base_covers_origin() {
        let base = "https://example.com/";
        assert!(url_in_scope("https://example.com/anything/deep", base));
        assert!(!url_in_scope("https://sub.example.com/x", base));
    }

    #[test]
    fn element_args_prefers_selector() {
        let mut d = driver_with_tools(&[]);
        d.last_elements = vec![Element {
            reference: "e3".into(),
            kind: "button".into(),
            role: None,
            name: "Save".into(),
            value: None,
            placeholder: None,
            input_type: None,
            href: None,
            selector: Some("#save-btn".into()),
            state: None,
            bounds: None,
            enabled: true,
            visible: true,
        }];
        assert_eq!(d.element_args("@e3"), json!({"selector": "#save-btn"}));
        assert_eq!(
            d.element_args("css=[data-t3pt-wall=\"agree\"]"),
            json!({"selector": "[data-t3pt-wall=\"agree\"]"})
        );
        assert_eq!(d.element_args("e3"), json!({"selector": "#save-btn"}));
        assert_eq!(d.element_args("e99"), json!({"ref": "e99"}));
    }

    #[test]
    fn click_text_resolves_via_last_snapshot() {
        let d = driver_with_tools(&[]);
        let mut d = d;
        d.last_elements = vec![Element {
            reference: "e7".into(),
            kind: "link".into(),
            role: None,
            name: "View Profile".into(),
            value: None,
            placeholder: None,
            input_type: None,
            href: None,
            selector: Some("a.profile".into()),
            state: None,
            bounds: None,
            enabled: true,
            visible: true,
        }];
        let (tool, args) = d.map_action(&DriverAction::ClickText {
            text: "profile".into(),
        }).unwrap();
        assert_eq!(tool, tool_names::CLICK);
        assert_eq!(args, json!({"selector": "a.profile"}));
        assert!(d
            .map_action(&DriverAction::ClickText { text: "missing".into() })
            .is_err());
    }

    #[test]
    fn evaluate_and_wait_use_bridge_schema_args() {
        let d = driver_with_tools(&[]);
        let (_, args) = d
            .map_action(&DriverAction::Evaluate {
                script: "1+1".into(),
            })
            .unwrap();
        assert_eq!(args, json!({"code": "1+1"}));
        let (_, args) = d
            .map_action(&DriverAction::WaitFor {
                description: "page settles".into(),
                timeout_ms: 5000,
            })
            .unwrap();
        assert_eq!(args, json!({"condition": "load", "timeoutMs": 5000}));
    }

    #[test]
    fn accepts_tab_id_requires_schema_property() {
        let mut d = driver_with_tools(&["session_snapshot"]);
        assert!(d.accepts_tab_id("session_snapshot"));
        d.tools[0].input_schema = json!({"type":"object","properties":{}});
        assert!(!d.accepts_tab_id("session_snapshot"));
    }

    #[test]
    fn canvas_semantics_script_targets_the_flutter_placeholder_once() {
        assert!(ENABLE_CANVAS_SEMANTICS_JS.contains("flt-semantics-placeholder"));
        assert!(canvas_semantics_just_enabled("\"enabled\""));
        assert!(!canvas_semantics_just_enabled("\"none\""));
        assert!(!canvas_semantics_just_enabled("\"already\""));
        assert!(ENABLE_CANVAS_SEMANTICS_JS.contains("if (!flutter) return 'none'"));
    }

    #[test]
    fn profile_owner_pid_reads_only_per_bridge_names() {
        assert_eq!(profile_owner_pid("t3pt-incognito-01a2-b3700725-2094f37f"), Some(3700725));
        assert_eq!(profile_owner_pid("t3pt-incognito-01a2"), None);
        assert_eq!(profile_owner_pid("power-testing"), None);
        assert_eq!(profile_owner_pid("t3pt-incognito-01a2-b12-zz"), None);
    }

    #[test]
    fn sweep_removes_profiles_of_dead_engines_only() {
        let root = tempfile::tempdir().unwrap();
        for n in [
            "t3pt-incognito-r1-b111-0000000a",
            "t3pt-incognito-r1-b222-0000000b",
            "t3pt-incognito-r1",
            "power-testing",
        ] {
            std::fs::create_dir(root.path().join(n)).unwrap();
        }
        let removed = sweep_orphaned_profiles(root.path(), |pid| pid == 222);
        assert_eq!(removed, 1);
        let mut left: Vec<String> = std::fs::read_dir(root.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(left, ["power-testing", "t3pt-incognito-r1", "t3pt-incognito-r1-b222-0000000b"]);
    }

    #[test]
    fn relative_profiles_resolve_under_the_engine_home() {
        let r = resolve_profile_dir("t3pt-incognito-run1");
        assert!(r.ends_with("/profiles/t3pt-incognito-run1"), "{r}");
        assert!(std::path::Path::new(&r).is_absolute());
        assert_eq!(resolve_profile_dir("/abs/profile"), "/abs/profile");
        assert_eq!(resolve_profile_dir(""), "");
    }

    #[test]
    fn incognito_profiles_are_unique_per_bridge_and_named_profiles_are_shared() {
        let base = resolve_profile_dir("t3pt-incognito-run1");
        let a = per_bridge_profile(&base);
        std::thread::sleep(std::time::Duration::from_millis(2));
        let b = per_bridge_profile(&base);
        assert_ne!(a, b);
        assert!(a.starts_with(&base) && is_ephemeral_profile(&a));
        assert_eq!(per_bridge_profile("/home/u/.t3pt/profiles/signed-in"), "/home/u/.t3pt/profiles/signed-in");
        assert!(!is_ephemeral_profile(&base));
    }

    #[test]
    fn spec_env_profile_is_resolved_after_the_merge() {
        let mut spec = BridgeSpec::with_command(vec!["true".into()]);
        spec.env.insert("T3RNEL_SESSION_PROFILE".into(), "t3pt-incognito-runX".into());
        let d = SessionBridgeDriver::new(spec);
        let env = d.bridge_env(&SessionSpec::default());
        let p = &env.iter().find(|(k, _)| k == "T3RNEL_SESSION_PROFILE").unwrap().1;
        assert!(std::path::Path::new(p).is_absolute(), "{p}");
        assert!(p.contains("/profiles/t3pt-incognito-runX-b"), "{p}");
    }

    #[test]
    fn browsers_are_found_by_their_exact_profile_flag() {
        let root = tempfile::tempdir().unwrap();
        let mk = |pid: &str, args: &[&str]| {
            let d = root.path().join(pid);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("cmdline"), args.join("\0")).unwrap();
        };
        mk("101", &["/opt/google/chrome/chrome", "--remote-debugging-port=0", "--user-data-dir=/p/t3pt-incognito-b9-aa"]);
        mk("102", &["/opt/google/chrome/chrome", "--user-data-dir=/p/t3pt-incognito-b9-aa-other"]);
        mk("103", &["/usr/bin/bash", "-c", "grep --user-data-dir=/p/t3pt-incognito-b9-aa"]);
        mk("self", &["ignored"]);
        let mut pids = browser_pids_for_profile(root.path(), "/p/t3pt-incognito-b9-aa");
        pids.sort();
        // 103 mentions the profile inside one longer argument, so it is not a match.
        assert_eq!(pids, vec![101]);
        assert!(browser_pids_for_profile(root.path(), "/p/none").is_empty());
    }

    #[test]
    fn typing_without_a_reference_targets_the_focused_element() {
        let d = driver_with_tools(&[]);
        let (tool, args) = d
            .map_action(&DriverAction::Type { reference: None, text: "abc".into() })
            .unwrap();
        assert_eq!(tool, tool_names::TYPE);
        assert_eq!(args, json!({"text": "abc", "selector": ":focus"}));
    }

    #[test]
    fn only_empty_tabs_count_as_blank() {
        assert!(is_blank_tab_url("about:blank"));
        assert!(is_blank_tab_url("chrome://newtab/"));
        assert!(!is_blank_tab_url("https://test.example/"));
    }

    #[test]
    fn bridge_browsers_get_no_session_bus_so_they_stay_in_the_engine_cgroup() {
        let d = SessionBridgeDriver::new(BridgeSpec::with_command(vec!["true".into()]));
        let env = d.bridge_env(&SessionSpec::default());
        let bus = &env.iter().find(|(k, _)| k == "DBUS_SESSION_BUS_ADDRESS").unwrap().1;
        assert_eq!(bus, NO_SESSION_BUS);
        // A project that really needs the bus can still hand one in.
        let mut session = SessionSpec::default();
        session.env.insert("DBUS_SESSION_BUS_ADDRESS".into(), "unix:path=/run/user/1/bus".into());
        let env = d.bridge_env(&session);
        let bus = &env.iter().find(|(k, _)| k == "DBUS_SESSION_BUS_ADDRESS").unwrap().1;
        assert_eq!(bus, "unix:path=/run/user/1/bus");
    }
}
