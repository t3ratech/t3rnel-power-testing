//! Deterministic ADB driver for Android surfaces.

use crate::traits::*;
use async_trait::async_trait;
use std::process::Stdio;
use tokio::process::Command;

const ADB_CMD_TIMEOUT_SECS: u64 = 30;
const ADB_MAX_OUTPUT_BYTES: usize = 8 * 1024 * 1024;

pub struct AdbDriver {
    serial: Option<String>,
    screen: Option<(u32, u32)>,
    dump_id: String,
    pub cached_elements: Vec<Element>,
}

impl AdbDriver {
    pub fn new() -> Self {
        Self::with_serial(None)
    }

    pub fn with_serial(serial: Option<String>) -> Self {
        let short = uuid::Uuid::now_v7().simple().to_string();
        Self {
            serial: serial.filter(|s| !s.trim().is_empty()),
            screen: None,
            dump_id: short[..12].to_string(),
            cached_elements: vec![],
        }
    }

    pub async fn detect(&mut self) -> Result<String, DriverError> {
        if let Some(s) = &self.serial {
            return Ok(s.clone());
        }
        let out = run_adb(&["devices"]).await?;
        let serial = out
            .lines()
            .skip(1)
            .find_map(|l| {
                let mut parts = l.split_whitespace();
                let serial = parts.next()?;
                let state = parts.next()?;
                if state == "device" {
                    Some(serial.to_string())
                } else {
                    None
                }
            })
            .ok_or_else(|| DriverError::Unavailable("no authorized adb device".into()))?;
        self.serial = Some(serial.clone());
        Ok(serial)
    }

    async fn adb(&self, args: &[&str]) -> Result<String, DriverError> {
        let serial = self.serial.clone().unwrap_or_default();
        let mut full: Vec<&str> = Vec::new();
        if !serial.is_empty() {
            full.push("-s");
            full.push(&serial);
        }
        full.extend_from_slice(args);
        run_adb(&full).await
    }

    async fn shell_args(&self, args: &[&str]) -> Result<String, DriverError> {
        let mut full = vec!["shell"];
        full.extend_from_slice(args);
        self.adb(&full).await
    }

    async fn screencap(&self) -> Result<Vec<u8>, DriverError> {
        let serial = self.serial.clone().unwrap_or_default();
        let mut cmd = Command::new("adb");
        cmd.kill_on_drop(true);
        if !serial.is_empty() {
            cmd.arg("-s").arg(&serial);
        }
        let fut = cmd
            .args(["exec-out", "screencap", "-p"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output();
        let out = tokio::time::timeout(
            std::time::Duration::from_secs(ADB_CMD_TIMEOUT_SECS),
            fut,
        )
        .await
        .map_err(|_| DriverError::Timeout("adb screencap".into()))?
        .map_err(|e| DriverError::Transport(e.to_string()))?;
        if !out.status.success() {
            return Err(DriverError::Tool(
                String::from_utf8_lossy(&out.stderr).to_string(),
            ));
        }
        if out.stdout.len() > ADB_MAX_OUTPUT_BYTES {
            return Err(DriverError::Tool("adb screencap output exceeds size cap".into()));
        }
        Ok(out.stdout)
    }

    async fn uiautomator_dump(&self) -> Result<String, DriverError> {
        let remote_path = format!("/data/local/tmp/t3pt-ui-{}.xml", self.dump_id);
        let q = sh_quote(&remote_path);
        let script = format!(
            "uiautomator dump {q} >/dev/null 2>&1 && cat {q}; rm -f {q}"
        );
        self.shell_args(&["sh", "-c", &script]).await
    }
}

impl Default for AdbDriver {
    fn default() -> Self {
        Self::new()
    }
}

fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\"'\"'"))
}

async fn run_adb(args: &[&str]) -> Result<String, DriverError> {
    let mut cmd = Command::new("adb");
    cmd.args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let out = tokio::time::timeout(
        std::time::Duration::from_secs(ADB_CMD_TIMEOUT_SECS),
        cmd.output(),
    )
    .await
    .map_err(|_| DriverError::Timeout(format!("adb {}", args.first().copied().unwrap_or(""))))?
    .map_err(|e| DriverError::Transport(format!("adb: {}", e)))?;
    if !out.status.success() {
        return Err(DriverError::Tool(format!(
            "adb {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr)
        )));
    }
    let slice = &out.stdout[..out.stdout.len().min(ADB_MAX_OUTPUT_BYTES)];
    Ok(String::from_utf8_lossy(slice).to_string())
}

fn sanitize_android_input(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 2);
    for ch in text.chars() {
        match ch {
            ' ' => out.push_str("%s"),
            '\'' | '"' | '\\' | ';' | '&' | '|' | '<' | '>' | '$' | '`' | '(' | ')' => {
                out.push('\\');
                out.push(ch);
            }
            _ if !ch.is_control() => out.push(ch),
            _ => {}
        }
    }
    out
}

#[async_trait]
impl SurfaceDriver for AdbDriver {
    fn name(&self) -> &'static str {
        "adb"
    }

    async fn capabilities(&self) -> Capabilities {
        Capabilities {
            can_navigate: false,
            can_snapshot: true,
            can_screenshot: true,
            can_click: true,
            can_fill: true,
            can_type: true,
            can_select: false,
            can_press: true,
            can_evaluate: false,
            can_wait: true,
            can_record: false,
            can_set_network: false,
            can_set_geolocation: false,
            can_set_headers: false,
            can_intercept: false,
            can_vault_login: false,
            extra_tools: vec!["uiautomator_dump".into(), "logcat".into()],
        }
    }

    async fn open(&mut self, session: SessionSpec) -> Result<(), DriverError> {
        if let Some(s) = session.env.get("T3PT_ADB_SERIAL").or_else(|| session.env.get("ANDROID_SERIAL")) {
            if !s.trim().is_empty() {
                self.serial = Some(s.trim().to_string());
            }
        }
        self.detect().await?;
        if let Ok(size) = self.shell_args(&["wm", "size"]).await {
            if let Some((w, h)) = parse_size(&size) {
                self.screen = Some((w, h));
            }
        }
        if let Some(start) = &session.start_url {
            let trimmed = start.trim();
            let valid = !trimmed.is_empty()
                && !trimmed.starts_with('-')
                && trimmed
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "._-/".contains(c));
            if !valid && !trimmed.is_empty() {
                return Err(DriverError::Tool(format!(
                    "invalid Android launch target '{}'",
                    trimmed
                )));
            }
            if valid {
                if trimmed.contains('/') {
                    let _ = self.shell_args(&["am", "start", "-n", trimmed]).await;
                } else {
                    let _ = self
                        .shell_args(&[
                            "monkey",
                            "-p",
                            trimmed,
                            "-c",
                            "android.intent.category.LAUNCHER",
                            "1",
                        ])
                        .await;
                }
            }
        }
        Ok(())
    }

    async fn snapshot(&mut self) -> Result<Snapshot, DriverError> {
        let xml = self.uiautomator_dump().await?;
        let elements = parse_uiautomator(&xml);
        self.cached_elements = elements.clone();
        Ok(Snapshot {
            url: format!("adb://{}", self.serial.clone().unwrap_or_default()),
            title: current_activity(&xml),
            text_digest: text_digest(&xml),
            elements,
            a11y_tree: Some(xml),
            console_errors: vec![],
            failed_requests: vec![],
            build: None,
            head: None,
        })
    }

    async fn act(&mut self, action: DriverAction) -> Result<ActResult, DriverError> {
        let res = match action {
            DriverAction::Tap { x, y } => {
                let xs = (x as i64).to_string();
                let ys = (y as i64).to_string();
                self.shell_args(&["input", "tap", &xs, &ys]).await?;
                ActResult::ok()
            }
            DriverAction::Swipe { from, to } => {
                let x1 = (from.0 as i64).to_string();
                let y1 = (from.1 as i64).to_string();
                let x2 = (to.0 as i64).to_string();
                let y2 = (to.1 as i64).to_string();
                self.shell_args(&["input", "swipe", &x1, &y1, &x2, &y2, "300"])
                    .await?;
                ActResult::ok()
            }
            DriverAction::InputText { text } => {
                let escaped = sanitize_android_input(&text);
                self.shell_args(&["input", "text", &escaped]).await?;
                ActResult::ok()
            }
            DriverAction::KeyEvent { key } => {
                let code = keycode(&key)?;
                self.shell_args(&["input", "keyevent", &code]).await?;
                ActResult::ok()
            }
            DriverAction::Press { key } => {
                let code = keycode(&key)?;
                self.shell_args(&["input", "keyevent", &code]).await?;
                ActResult::ok()
            }
            DriverAction::Fill { reference, value } => {
                let bounds = find_element_by_ref(&self.cached_elements, &reference)
                    .and_then(|el| el.bounds)
                    .ok_or_else(|| {
                        DriverError::Tool(format!("no element with bounds: {}", reference))
                    })?;
                let cx = ((bounds.x + bounds.width / 2.0) as i64).to_string();
                let cy = ((bounds.y + bounds.height / 2.0) as i64).to_string();
                self.shell_args(&["input", "tap", &cx, &cy]).await?;
                tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                let escaped = sanitize_android_input(&value);
                self.shell_args(&["input", "text", &escaped]).await?;
                ActResult::ok()
            }
            DriverAction::Click { reference } => {
                let bounds = find_element_by_ref(&self.cached_elements, &reference)
                    .and_then(|el| el.bounds)
                    .ok_or_else(|| {
                        DriverError::Tool(format!("no element with bounds: {}", reference))
                    })?;
                let cx = ((bounds.x + bounds.width / 2.0) as i64).to_string();
                let cy = ((bounds.y + bounds.height / 2.0) as i64).to_string();
                self.shell_args(&["input", "tap", &cx, &cy]).await?;
                ActResult::ok()
            }
            DriverAction::ClickText { text } => {
                let xml = self.uiautomator_dump().await?;
                let els = parse_uiautomator(&xml);
                let found = els.iter().find(|e| {
                    e.name.contains(&text) || e.value.as_deref().unwrap_or("").contains(&text)
                });
                let bounds = found
                    .and_then(|el| el.bounds)
                    .ok_or_else(|| DriverError::Tool(format!("no element with text '{}'", text)))?;
                let cx = ((bounds.x + bounds.width / 2.0) as i64).to_string();
                let cy = ((bounds.y + bounds.height / 2.0) as i64).to_string();
                self.shell_args(&["input", "tap", &cx, &cy]).await?;
                ActResult::ok()
            }
            DriverAction::Screenshot => {
                let png = self.screencap().await?;
                ActResult {
                    ok: true,
                    error: None,
                    snapshot: None,
                    screenshot_png: Some(png),
                    notes: vec![],
                }
            }
            DriverAction::WaitFor {
                description,
                timeout_ms,
            } => {
                let deadline =
                    std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms);
                loop {
                    let xml = self.uiautomator_dump().await.unwrap_or_default();
                    if xml.contains(&description) {
                        break;
                    }
                    if std::time::Instant::now() > deadline {
                        return Err(DriverError::Timeout(description));
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(800)).await;
                }
                ActResult::ok()
            }
            DriverAction::Scroll { direction, amount } => {
                let (w, h) = self.screen.unwrap_or((1080, 2400));
                let cx = (w / 2) as i64;
                let cy = (h / 2) as i64;
                let dist = (amount.unwrap_or(600) as i64) * 2;
                let (x1, y1, x2, y2) = match direction {
                    ScrollDir::Down => (cx, cy, cx, cy - dist),
                    ScrollDir::Up => (cx, cy, cx, cy + dist),
                    ScrollDir::Left => (cx, cy, cx + dist, cy),
                    ScrollDir::Right => (cx, cy, cx - dist, cy),
                };
                self.shell_args(&[
                    "input",
                    "swipe",
                    &x1.to_string(),
                    &y1.to_string(),
                    &x2.to_string(),
                    &y2.to_string(),
                    "400",
                ])
                .await?;
                ActResult::ok()
            }
            other => return Err(DriverError::Unsupported(format!("adb: {:?}", other))),
        };
        if let Ok(xml) = self.uiautomator_dump().await {
            self.cached_elements = parse_uiautomator(&xml);
        }
        Ok(res)
    }

    async fn close(&mut self) -> Result<(), DriverError> {
        Ok(())
    }
}

fn parse_size(s: &str) -> Option<(u32, u32)> {
    let idx = s.find('x')?;
    let before = s[..idx].rsplit(|c: char| !c.is_ascii_digit()).next()?;
    let after: String = s[idx + 1..]
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    Some((before.parse().ok()?, after.parse().ok()?))
}

/// The foreground package: the first `package="..."` attribute in the dump. (It used to split on
/// `package=` and take the text before the first quote, which is always empty, and it only
/// looked at the first line, which in a real dump is the XML declaration.)
fn current_activity(xml: &str) -> String {
    xml.split_once("package=\"")
        .and_then(|(_, rest)| rest.split_once('"'))
        .map(|(pkg, _)| pkg.to_string())
        .unwrap_or_default()
}

fn text_digest(xml: &str) -> String {
    let mut out = String::new();
    for (idx, _) in xml.match_indices("text=\"") {
        let rest = &xml[idx + 6..];
        if let Some(end) = rest.find('"') {
            let t = &rest[..end];
            if !t.is_empty() {
                out.push_str(t);
                out.push(' ');
                if out.len() > 3500 {
                    break;
                }
            }
        }
    }
    out
}

fn parse_uiautomator(xml: &str) -> Vec<Element> {
    let mut out = Vec::new();
    let mut idx = 0usize;
    for (start, _) in xml.match_indices("<node ") {
        let end = xml[start..]
            .find("/>")
            .map(|e| start + e + 2)
            .unwrap_or(xml.len());
        let tag = &xml[start..end.min(xml.len())];
        idx += 1;
        let attr = |name: &str| -> Option<String> {
            let pat = format!("{}=\"", name);
            let i = tag.find(&pat)? + pat.len();
            let rest = &tag[i..];
            let j = rest.find('"')?;
            Some(rest[..j].to_string())
        };
        let text = attr("text").unwrap_or_default();
        let desc = attr("content-desc").unwrap_or_default();
        let cls = attr("class").unwrap_or_default();
        let rid = attr("resource-id").unwrap_or_default();
        let clickable = attr("clickable").map(|v| v == "true").unwrap_or(false);
        let enabled = attr("enabled").map(|v| v == "true").unwrap_or(true);
        let bounds = attr("bounds").and_then(|b| parse_bounds(&b));
        let name = if !text.is_empty() { text } else { desc };
        let kind = cls.rsplit('.').next().unwrap_or("View").to_string();
        let visible = clickable || !name.is_empty();
        out.push(Element {
            reference: format!("n{}", idx),
            kind,
            role: None,
            name,
            value: (attr("password").as_deref() == Some("true")).then(|| "•••".into()),
            placeholder: None,
            input_type: None,
            href: if rid.is_empty() { None } else { Some(rid) },
            selector: None,
            state: None,
            bounds,
            enabled,
            visible,
        });
    }
    out
}

fn parse_bounds(b: &str) -> Option<Bounds> {
    let inner = b.trim_start_matches('[').trim_end_matches(']');
    let parts: Vec<&str> = inner.split("][").collect();
    if parts.len() != 2 {
        return None;
    }
    let p1: Vec<i64> = parts[0].split(',').filter_map(|s| s.parse().ok()).collect();
    let p2: Vec<i64> = parts[1].split(',').filter_map(|s| s.parse().ok()).collect();
    if p1.len() != 2 || p2.len() != 2 {
        return None;
    }
    Some(Bounds {
        x: p1[0] as f64,
        y: p1[1] as f64,
        width: (p2[0] - p1[0]) as f64,
        height: (p2[1] - p1[1]) as f64,
    })
}

fn find_element_by_ref<'a>(elements: &'a [Element], reference: &str) -> Option<&'a Element> {
    let r = reference.trim_start_matches('n').trim_start_matches('@');
    elements.iter().find(|e| {
        e.reference == reference
            || e.reference == format!("n{}", r)
            || e.href.as_deref() == Some(reference)
            || e.name == reference
    })
}

fn keycode(key: &str) -> Result<String, DriverError> {
    let code = match key.to_lowercase().as_str() {
        "back" | "escape" => "4",
        "home" => "3",
        "enter" | "return" | "\n" => "66",
        "tab" => "61",
        "delete" | "del" | "backspace" => "67",
        "menu" => "82",
        "volume_up" => "24",
        "volume_down" => "25",
        "power" => "26",
        "camera" => "27",
        "search" => "84",
        k if !k.is_empty() && k.chars().all(|c| c.is_ascii_digit()) => return Ok(k.to_string()),
        other => {
            return Err(DriverError::Tool(format!(
                "unknown Android keycode: {}",
                other
            )))
        }
    };
    Ok(code.to_string())
}

impl ActResult {
    fn ok() -> Self {
        Self {
            ok: true,
            error: None,
            snapshot: None,
            screenshot_png: None,
            notes: vec![],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sh_quote_and_sanitize_android_input_escape_shell_metacharacters() {
        assert_eq!(sh_quote("/tmp/a'b.xml"), "'/tmp/a'\"'\"'b.xml'");
        assert_eq!(
            sanitize_android_input("hello world;$`()"),
            "hello%sworld\\;\\$\\`\\(\\)"
        );
    }

    #[test]
    fn parse_size_and_parse_bounds_extract_coordinates() {
        assert_eq!(parse_size("Physical size: 1080x2400\n"), Some((1080, 2400)));
        assert_eq!(parse_size("no dimensions"), None);

        let b = parse_bounds("[10,20][110,220]").expect("bounds");
        assert_eq!(b.x, 10.0);
        assert_eq!(b.y, 20.0);
        assert_eq!(b.width, 100.0);
        assert_eq!(b.height, 200.0);
        assert!(parse_bounds("[10,20]").is_none());
    }

    #[test]
    fn parse_uiautomator_extracts_clickable_and_text_nodes() {
        let xml = r#"<hierarchy rotation="0" package="com.example.shop"><node index="0" text="Checkout" resource-id="com.example.shop:id/btn_checkout" class="android.widget.Button" content-desc="" clickable="true" enabled="true" bounds="[40,800][500,920]"/><node index="1" text="" content-desc="Cart icon" class="android.widget.ImageView" clickable="false" enabled="false" bounds="[0,0][48,48]"/></hierarchy>"#;
        let els = parse_uiautomator(xml);
        assert_eq!(els.len(), 2);
        assert_eq!(els[0].name, "Checkout");
        assert_eq!(els[0].kind, "Button");
        assert!(els[0].visible);
        assert!(find_element_by_ref(&els, "n1").is_some());
        assert!(find_element_by_ref(&els, "com.example.shop:id/btn_checkout").is_some());
        assert_eq!(current_activity(xml), "com.example.shop");
        let with_decl = format!("<?xml version='1.0' encoding='UTF-8' standalone='yes' ?>\n{xml}");
        assert_eq!(current_activity(&with_decl), "com.example.shop");
        assert_eq!(current_activity("<hierarchy/>"), "");
        assert!(text_digest(xml).contains("Checkout"));
    }

    // uiautomator writes password="false" on every ordinary node.
    #[test]
    fn only_password_nodes_are_masked() {
        let els = parse_uiautomator(
            r#"<hierarchy><node text="Checkout" class="android.widget.Button" password="false" bounds="[0,0][9,9]"/><node text="••••••" class="android.widget.EditText" password="true" bounds="[0,9][9,18]"/></hierarchy>"#,
        );
        assert_eq!(els[0].value, None);
        assert_eq!(els[1].value.as_deref(), Some("•••"));
    }

    #[test]
    fn keycode_maps_named_and_numeric_keys_and_rejects_unknown() {
        assert_eq!(keycode("back").unwrap(), "4");
        assert_eq!(keycode("ENTER").unwrap(), "66");
        assert_eq!(keycode("29").unwrap(), "29");
        assert!(keycode("not-a-key").is_err());
    }
}
