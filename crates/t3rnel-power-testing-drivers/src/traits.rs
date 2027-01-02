//! Driver traits and normalized snapshot/action models.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Capabilities {
    pub can_navigate: bool,
    pub can_snapshot: bool,
    pub can_screenshot: bool,
    pub can_click: bool,
    pub can_fill: bool,
    pub can_type: bool,
    pub can_select: bool,
    pub can_press: bool,
    pub can_evaluate: bool,
    pub can_wait: bool,
    pub can_record: bool,
    pub can_set_network: bool,
    pub can_set_geolocation: bool,
    pub can_set_headers: bool,
    pub can_intercept: bool,
    pub can_vault_login: bool,
    #[serde(default)]
    pub extra_tools: Vec<String>,
}

impl Capabilities {
    pub fn web_full() -> Self {
        Self {
            can_navigate: true,
            can_snapshot: true,
            can_screenshot: true,
            can_click: true,
            can_fill: true,
            can_type: true,
            can_select: true,
            can_press: true,
            can_evaluate: true,
            can_wait: true,
            can_record: true,
            can_set_network: true,
            can_set_geolocation: true,
            can_set_headers: true,
            can_intercept: true,
            can_vault_login: true,
            extra_tools: vec![],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Element {
    pub reference: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    /// An `<input>`'s type, when the driver reports it. Absent means unknown, never "text".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub href: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selector: Option<String>,
    /// What the control is showing: "expanded", "unchecked", "disabled", "opens a menu".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<Bounds>,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub visible: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Bounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// What the page declares about itself. A snapshot without it means nobody read the head, which
/// is not the same as a page that declares nothing.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PageHead {
    /// Required, so an answer of some other shape is not taken for an empty head.
    pub lang: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub og_title: Option<String>,
    #[serde(default)]
    pub og_description: Option<String>,
    #[serde(default)]
    pub canonical: Option<String>,
}

/// The expression that reads a [`PageHead`] from the document.
pub const PAGE_HEAD_JS: &str = "(() => { const content = q => document.querySelector(q)?.getAttribute('content') || null; return { lang: document.documentElement.getAttribute('lang') || '', description: content('meta[name=\"description\" i]'), og_title: content('meta[property=\"og:title\"]'), og_description: content('meta[property=\"og:description\"]'), canonical: document.querySelector('link[rel=\"canonical\"]')?.getAttribute('href') || null }; })()";

impl PageHead {
    /// Reads what an evaluate tool printed: the object itself, one wrapped as `{"result": …}`, or
    /// one inside the tool's own prose.
    pub fn from_tool_text(text: &str) -> Option<Self> {
        let start = text.find('{')?;
        let value: serde_json::Value =
            serde_json::Deserializer::from_str(&text[start..]).into_iter().next()?.ok()?;
        match value.get("result") {
            Some(serde_json::Value::String(inner)) => serde_json::from_str(inner).ok(),
            Some(inner) => serde_json::from_value(inner.clone()).ok(),
            None => serde_json::from_value(value).ok(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Snapshot {
    pub url: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub text_digest: String,
    #[serde(default)]
    pub elements: Vec<Element>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub a11y_tree: Option<String>,
    #[serde(default)]
    pub console_errors: Vec<String>,
    #[serde(default)]
    pub failed_requests: Vec<FailedRequest>,
    #[serde(default)]
    pub build: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<PageHead>,
}


#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FailedRequest {
    pub url: String,
    pub status: Option<u16>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum DriverAction {
    Navigate { url: String },
    Click { reference: String },
    ClickText { text: String },
    Fill { reference: String, value: String },
    Type { reference: Option<String>, text: String },
    Select { reference: String, value: String },
    Press { key: String },
    Scroll { direction: ScrollDir, amount: Option<u32> },
    WaitFor { description: String, timeout_ms: u64 },
    Evaluate { script: String },
    Screenshot,
    Back,
    Forward,
    Reload,
    SetViewport {
        width: u32,
        height: u32,
        device_scale: Option<f64>,
        mobile: Option<bool>,
    },
    SetLocale { locale: String },
    SetTheme { theme: String },
    SetGeolocation { lat: f64, lon: f64 },
    SetNetworkCondition { profile: String },
    SetExtraHeaders { headers: BTreeMap<String, String> },
    EmulateMedia { features: BTreeMap<String, String> },
    SetCookie {
        name: String,
        value: String,
        domain: Option<String>,
        path: Option<String>,
    },
    ClearCookies,
    VaultLogin { entry: String },
    Tap { x: f64, y: f64 },
    Swipe { from: (f64, f64), to: (f64, f64) },
    InputText { text: String },
    KeyEvent { key: String },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScrollDir {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActResult {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<Snapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screenshot_png: Option<Vec<u8>>,
    #[serde(default)]
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionSpec {
    pub profile: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewport: Option<(u32, u32)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color_scheme: Option<String>,
    #[serde(default)]
    pub headed: bool,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Stable key (e.g. surface id) used by drivers that can persist tab
    /// identity across runs, so a resumed test reuses its tab only when it is
    /// still on an in-scope page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab_key: Option<String>,
}

impl Default for SessionSpec {
    fn default() -> Self {
        Self {
            profile: "default".into(),
            start_url: None,
            viewport: Some((1280, 800)),
            locale: None,
            color_scheme: None,
            headed: false,
            env: Default::default(),
            tab_key: None,
        }
    }
}

#[async_trait::async_trait]
pub trait SurfaceDriver {
    fn name(&self) -> &'static str;
    async fn capabilities(&self) -> Capabilities;
    async fn open(&mut self, session: SessionSpec) -> Result<(), DriverError>;
    async fn snapshot(&mut self) -> Result<Snapshot, DriverError>;
    async fn act(&mut self, action: DriverAction) -> Result<ActResult, DriverError>;
    async fn close(&mut self) -> Result<(), DriverError>;
}

pub type BoxedDriver = Box<dyn SurfaceDriver + Send + Sync>;

#[derive(Debug, thiserror::Error)]
pub enum DriverError {
    #[error("driver not available: {0}")]
    Unavailable(String),
    #[error("tool failed: {0}")]
    Tool(String),
    #[error("timeout waiting for {0}")]
    Timeout(String),
    #[error("session closed")]
    Closed,
    #[error("unsupported action for this driver: {0}")]
    Unsupported(String),
    #[error("transport: {0}")]
    Transport(String),
}

impl DriverError {
    /// Whether the tester's own connection to the browser or device is gone. Such an error says
    /// nothing about the system under test.
    pub fn is_connection_lost(&self) -> bool {
        matches!(self, Self::Closed | Self::Transport(_) | Self::Unavailable(_))
    }
}

#[cfg(test)]
mod tests {
    use super::PageHead;

    #[test]
    fn a_head_is_read_from_each_shape_a_tool_prints() {
        let head = r#"{"lang":"en","description":"Jobs"}"#;
        let wanted = PageHead::from_tool_text(head).unwrap();
        assert_eq!(wanted.description.as_deref(), Some("Jobs"));
        let wrapped_text = serde_json::json!({ "result": head }).to_string();
        let wrapped_object = format!(r#"{{"result":{head}}}"#);
        let prose = format!("### Result\n{head}\n### Ran code\n```js\nawait page.evaluate('() => {{}}')\n```");
        for text in [wrapped_text, wrapped_object, prose] {
            assert_eq!(PageHead::from_tool_text(&text).as_ref(), Some(&wanted), "{text}");
        }
        // Another tool's answer is not an empty head.
        assert_eq!(PageHead::from_tool_text(r#"{"headings":[]}"#), None);
        assert_eq!(PageHead::from_tool_text("no result"), None);
    }
}

/// Resolves once the page has stopped redrawing, so a snapshot taken after a navigation or a click
/// sees the screen a person would see and not a single-page app that has not rendered yet. A page
/// with nothing to interact with is given longer; eight seconds at most.
pub const SETTLE_JS: &str = "new Promise(done => { const started = Date.now(); let last = started; \
const seen = new MutationObserver(() => { last = Date.now(); }); \
seen.observe(document, {subtree: true, childList: true, characterData: true}); \
(function check() { const now = Date.now(); \
const usable = document.querySelector('a[href],button,input,select,textarea,[role=button],flt-semantics'); \
if ((document.readyState === 'complete' && now - last >= 500 && (usable || now - started >= 4000)) || now - started >= 8000) \
{ seen.disconnect(); done(true); } else { setTimeout(check, 100); } })(); })";
