//! Looks at a browser extension: what its manifest asks for, and each of its own pages opened in a real browser at
//! the size a person would see it.
//!
//! The extension is loaded through the DevTools protocol (`Extensions.loadUnpacked`), which branded Chrome still
//! honours although it ignores `--load-extension`. Nothing is clicked. A dialog a page opens by itself is dismissed,
//! because it stops the page until somebody answers.

use crate::browser::{evaluate, nameless_nodes, PROBE};
use crate::cdp::{Cdp, CdpError, Event};
use crate::facts::{Element, Page};
use crate::text::{cap, clean};
use anyhow::Context;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use t3rnel_power_testing_core::enums::Severity;
use tokio::process::Command;

/// One thing wrong with the extension.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Finding {
    pub check: &'static str,
    pub severity: Severity,
    /// The manifest, a page of the extension, or its background worker.
    pub place: String,
    pub detail: String,
}

/// A page the extension shows to a person, and the size it is shown at.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ExtensionPage {
    pub kind: &'static str,
    pub file: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub name: String,
    pub version: String,
    pub pages: Vec<ExtensionPage>,
    pub findings: Vec<Finding>,
}

#[derive(Debug, Clone)]
pub struct Options {
    pub chrome: PathBuf,
    /// Show the browser window.
    pub headed: bool,
}

fn finding(check: &'static str, severity: Severity, place: &str, detail: impl Into<String>) -> Finding {
    Finding { check, severity, place: place.to_string(), detail: detail.into() }
}

fn strings(value: &Value) -> Vec<&str> {
    value.as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default()
}

/// A path the manifest gives, without its leading slash, query or fragment.
fn local(path: &str) -> &str {
    path.trim_start_matches('/').split(['?', '#']).next().unwrap_or("")
}

/// The pages the manifest declares, then any other page at the top of the folder.
pub fn pages(dir: &Path, manifest: &Value) -> Vec<ExtensionPage> {
    let mut found: Vec<ExtensionPage> = Vec::new();
    let mut add = |kind: &'static str, path: Option<&str>, width: u32, height: u32| {
        let Some(file) = path.map(local).filter(|f| !f.is_empty()) else { return };
        if !found.iter().any(|p| p.file == file) {
            found.push(ExtensionPage { kind, file: file.to_string(), width, height });
        }
    };
    let action = if manifest["action"].is_object() { &manifest["action"] } else { &manifest["browser_action"] };
    add("popup", action["default_popup"].as_str(), 400, 600);
    add("side panel", manifest["side_panel"]["default_path"].as_str(), 360, 700);
    add("side panel", manifest["sidebar_action"]["default_panel"].as_str(), 360, 700);
    add("options page", manifest["options_page"].as_str(), 1280, 800);
    add("options page", manifest["options_ui"]["page"].as_str(), 1280, 800);
    if let Some(overrides) = manifest["chrome_url_overrides"].as_object() {
        for page in overrides.values() {
            add("override page", page.as_str(), 1280, 800);
        }
    }
    let devtools = manifest["devtools_page"].as_str().map(local).unwrap_or("");
    let mut others: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.ends_with(".html") && n != devtools)
        .collect();
    others.sort();
    for name in others {
        add("page", Some(&name), 1280, 800);
    }
    found
}

/// Every file the manifest names, with the key that names it.
fn named_files(manifest: &Value) -> Vec<(&'static str, String)> {
    let mut files = Vec::new();
    let mut add = |key: &'static str, path: Option<&str>| {
        if let Some(path) = path.map(local).filter(|p| !p.is_empty() && !p.contains('*')) {
            files.push((key, path.to_string()));
        }
    };
    add("background.service_worker", manifest["background"]["service_worker"].as_str());
    for script in strings(&manifest["background"]["scripts"]) {
        add("background.scripts", Some(script));
    }
    for key in ["action", "browser_action"] {
        add("action.default_popup", manifest[key]["default_popup"].as_str());
        match &manifest[key]["default_icon"] {
            Value::String(icon) => add("action.default_icon", Some(icon)),
            Value::Object(icons) => icons.values().for_each(|i| add("action.default_icon", i.as_str())),
            _ => {}
        }
    }
    if let Some(icons) = manifest["icons"].as_object() {
        icons.values().for_each(|i| add("icons", i.as_str()));
    }
    add("side_panel.default_path", manifest["side_panel"]["default_path"].as_str());
    add("options_page", manifest["options_page"].as_str());
    add("options_ui.page", manifest["options_ui"]["page"].as_str());
    add("devtools_page", manifest["devtools_page"].as_str());
    for entry in manifest["content_scripts"].as_array().into_iter().flatten() {
        for file in strings(&entry["js"]).into_iter().chain(strings(&entry["css"])) {
            add("content_scripts", Some(file));
        }
    }
    files
}

fn every_site(pattern: &str) -> bool {
    matches!(pattern, "<all_urls>" | "*://*/*" | "http://*/*" | "https://*/*")
}

fn message_name(text: &str) -> Option<&str> {
    text.strip_prefix("__MSG_")?.strip_suffix("__").filter(|n| !n.starts_with("@@"))
}

fn message_names(value: &Value, into: &mut BTreeSet<String>) {
    match value {
        Value::String(text) => into.extend(message_name(text).map(str::to_string)),
        Value::Array(items) => items.iter().for_each(|v| message_names(v, into)),
        Value::Object(map) => map.values().for_each(|v| message_names(v, into)),
        _ => {}
    }
}

/// The default language's messages, keyed in lower case because Chrome matches names without regard to case.
fn messages(dir: &Path, manifest: &Value) -> Vec<(String, String)> {
    let locale = manifest["default_locale"].as_str().unwrap_or("");
    let read: Value = std::fs::read_to_string(dir.join("_locales").join(locale).join("messages.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    read.as_object()
        .into_iter()
        .flatten()
        .map(|(k, v)| (k.to_lowercase(), v["message"].as_str().unwrap_or("").to_string()))
        .collect()
}

/// What can be said from the folder alone.
pub fn check_manifest(dir: &Path, manifest: &Value) -> Vec<Finding> {
    let mut found = Vec::new();
    let place = "manifest.json";
    let version = manifest["manifest_version"].as_u64().unwrap_or(0);
    if version < 3 {
        found.push(finding("EXT-001", Severity::High, place, format!("Manifest version {version}; the stores take version 3")));
    }

    let matched = manifest["content_scripts"].as_array().into_iter().flatten().flat_map(|c| strings(&c["matches"]));
    let asked = strings(&manifest["host_permissions"])
        .into_iter()
        .chain(strings(&manifest["permissions"]))
        .chain(matched)
        .find(|p| every_site(p));
    if let Some(pattern) = asked {
        found.push(finding(
            "EXT-002",
            Severity::Medium,
            place,
            format!("Asks for every website at install ({pattern}); ask for a site when it is first used"),
        ));
    }

    let csp = match &manifest["content_security_policy"] {
        Value::String(policy) => policy.clone(),
        other => other["extension_pages"].as_str().unwrap_or("").to_string(),
    };
    let script_rule = csp.split(';').map(str::trim).find(|d| d.starts_with("script-src")).unwrap_or("");
    if let Some(loose) = script_rule
        .split_whitespace()
        .find(|s| matches!(*s, "'unsafe-eval'" | "'unsafe-inline'") || s.starts_with("http"))
    {
        found.push(finding("EXT-003", Severity::High, place, format!("The content security policy lets scripts use {loose}")));
    }

    let mut missing = BTreeSet::new();
    for (key, file) in named_files(manifest) {
        if !dir.join(&file).is_file() && missing.insert(file.clone()) {
            found.push(finding("EXT-004", Severity::High, place, format!("{key} names {file}, which is not in the folder")));
        }
    }

    let open_to_all = manifest["web_accessible_resources"].as_array().is_some_and(|entries| {
        entries.iter().any(|e| {
            e.is_string() || (!strings(&e["resources"]).is_empty() && strings(&e["matches"]).iter().any(|m| every_site(m)))
        })
    });
    if open_to_all {
        found.push(finding(
            "EXT-005",
            Severity::Medium,
            place,
            "Files are readable by every website, so any page can tell that the extension is installed",
        ));
    }

    if manifest["icons"]["128"].as_str().is_none() {
        found.push(finding("EXT-006", Severity::Low, place, "No 128 pixel icon, which the stores and the install dialog use"));
    }

    let remote = regex::Regex::new(r#"(?is)<script[^>]*\ssrc\s*=\s*["']?((?:https?:)?//[^"'\s>]+)"#)
        .expect("a fixed expression");
    for page in pages(dir, manifest) {
        let Ok(html) = std::fs::read_to_string(dir.join(&page.file)) else { continue };
        if let Some(hit) = remote.captures(&html) {
            found.push(finding(
                "EXT-007",
                Severity::High,
                &page.file,
                format!("Loads a script from another server ({}), which version 3 forbids", cap(&hit[1], 120)),
            ));
        }
    }

    let mut used = BTreeSet::new();
    message_names(manifest, &mut used);
    let known: BTreeSet<String> = messages(dir, manifest).into_iter().map(|(k, _)| k).collect();
    for name in used.iter().filter(|n| !known.contains(&n.to_lowercase())) {
        found.push(finding(
            "EXT-008",
            Severity::High,
            place,
            format!("__MSG_{name}__ is not in the default language's messages.json"),
        ));
    }
    found
}

/// What a page or the worker said went wrong, and whether it was only a request that failed.
fn error_text(event: &Event) -> Option<(bool, String)> {
    let p = &event.params;
    let mut request = false;
    let text = match event.method.as_str() {
        "Runtime.exceptionThrown" => {
            let d = &p["exceptionDetails"];
            d["exception"]["description"].as_str().or(d["text"].as_str())?.to_string()
        }
        "Runtime.consoleAPICalled" if p["type"] == "error" => p["args"]
            .as_array()?
            .iter()
            .filter_map(|a| a["value"].as_str().or(a["description"].as_str()).map(str::to_string))
            .collect::<Vec<_>>()
            .join(" "),
        "Log.entryAdded" if p["entry"]["level"] == "error" => {
            let entry = &p["entry"];
            request = entry["source"] == "network";
            format!("{} {}", entry["text"].as_str().unwrap_or(""), entry["url"].as_str().unwrap_or(""))
        }
        _ => return None,
    };
    let text = clean(&text);
    (!text.is_empty()).then(|| (request, cap(&text, 240)))
}

type Heard = Arc<Mutex<Vec<Event>>>;

struct Browser {
    cdp: Cdp,
    heard: Heard,
    child: tokio::process::Child,
    _profile: tempfile::TempDir,
}

impl Browser {
    async fn launch(options: &Options) -> anyhow::Result<Self> {
        let profile = tempfile::Builder::new().prefix("t3pt-extension-").tempdir().context("no temporary directory")?;
        let mut args: Vec<String> = [
            "--remote-debugging-pipe",
            "--enable-unsafe-extension-debugging",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-networking",
            "--disable-component-update",
            "--disable-default-apps",
            "--disable-sync",
            "--password-store=basic",
            "--mute-audio",
            "--window-size=1366,850",
        ]
        .map(String::from)
        .to_vec();
        if !options.headed {
            args.push("--headless=new".into());
        }
        args.push(format!("--user-data-dir={}", profile.path().display()));
        args.push("about:blank".into());
        // Chrome reads commands on descriptor 3 and answers on 4; the shell moves our two pipes there.
        let mut command = Command::new("/bin/sh");
        command
            .arg("-c")
            .arg(r#"exec "$@" 3<&0 4>&1 0</dev/null 1>/dev/null"#)
            .arg("sh")
            .arg(&options.chrome)
            .args(args)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("LANG", "C.UTF-8")
            .env("HOME", profile.path())
            .env("XDG_CONFIG_HOME", profile.path())
            .env("XDG_CACHE_HOME", profile.path())
            .env("DBUS_SESSION_BUS_ADDRESS", "disabled:")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .process_group(0)
            .kill_on_drop(true);
        if options.headed {
            for name in ["DISPLAY", "WAYLAND_DISPLAY", "XDG_RUNTIME_DIR"] {
                if let Some(value) = std::env::var_os(name) {
                    command.env(name, value);
                }
            }
            // The profile is its own HOME, so the display's key has to be named.
            let key = std::env::var_os("XAUTHORITY")
                .or_else(|| std::env::var_os("HOME").map(|h| Path::new(&h).join(".Xauthority").into_os_string()));
            if let Some(key) = key {
                command.env("XAUTHORITY", key);
            }
        }
        let mut child = command.spawn().context("could not start the browser")?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            anyhow::bail!("could not reach the browser");
        };
        let (cdp, mut events) = Cdp::connect(stdin, stdout);
        let heard: Heard = Arc::default();
        let (into, answer) = (heard.clone(), cdp.clone());
        tokio::spawn(async move {
            while let Some(event) = events.recv().await {
                if event.method == "Page.javascriptDialogOpening" {
                    answer.tell(&event.session, "Page.handleJavaScriptDialog", json!({"accept": false}));
                } else if event.method == "Page.loadEventFired" || error_text(&event).is_some() {
                    into.lock().unwrap().push(event);
                }
            }
        });
        cdp.call_within(Duration::from_secs(40), "", "Browser.getVersion", json!({}))
            .await
            .with_context(|| format!("{} did not start", options.chrome.display()))?;
        Ok(Self { cdp, heard, child, _profile: profile })
    }

    async fn attach(&self, target: &str) -> Result<String, CdpError> {
        let session = self.cdp.call("", "Target.attachToTarget", json!({"targetId": target, "flatten": true})).await?;
        Ok(session["sessionId"].as_str().unwrap_or("").to_string())
    }

    /// The errors heard on one session, each once.
    fn errors(&self, session: &str, place: &str) -> Vec<Finding> {
        let heard = self.heard.lock().unwrap();
        let unique: BTreeSet<(bool, String)> =
            heard.iter().filter(|e| e.session == session).filter_map(error_text).collect();
        unique
            .into_iter()
            .take(10)
            .map(|(request, text)| match request {
                false => finding("EXT-102", Severity::High, place, format!("Script error: {text}")),
                true => finding("EXT-106", Severity::Low, place, format!("A request failed: {text}")),
            })
            .collect()
    }

    async fn worker(&self, id: &str) -> Result<Option<String>, CdpError> {
        let prefix = format!("chrome-extension://{id}/");
        for _ in 0..20 {
            let targets = self.cdp.call("", "Target.getTargets", json!({})).await?;
            let worker = targets["targetInfos"].as_array().into_iter().flatten().find(|t| {
                t["type"] == "service_worker" && t["url"].as_str().is_some_and(|u| u.starts_with(&prefix))
            });
            if let Some(worker) = worker {
                return Ok(worker["targetId"].as_str().map(str::to_string));
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        Ok(None)
    }

    async fn look(&self, id: &str, page: &ExtensionPage) -> anyhow::Result<Vec<Finding>> {
        let target = self.cdp.call("", "Target.createTarget", json!({"url": "about:blank", "newWindow": true})).await?;
        let target = target["targetId"].as_str().unwrap_or("").to_string();
        let session = self.attach(&target).await?;
        for (method, params) in [
            ("Page.enable", json!({})),
            ("Runtime.enable", json!({})),
            ("Log.enable", json!({})),
            (
                "Emulation.setDeviceMetricsOverride",
                json!({"width": page.width, "height": page.height, "deviceScaleFactor": 1, "mobile": false}),
            ),
        ] {
            self.cdp.call(&session, method, params).await?;
        }
        let url = format!("chrome-extension://{id}/{}", page.file);
        let went = self.cdp.call(&session, "Page.navigate", json!({"url": url})).await?;
        let mut found = Vec::new();
        if let Some(why) = went["errorText"].as_str().filter(|e| !e.is_empty()) {
            found.push(finding("EXT-101", Severity::High, &page.file, format!("The {} did not load: {why}", page.kind)));
        } else {
            for _ in 0..40 {
                let loaded =
                    self.heard.lock().unwrap().iter().any(|e| e.session == session && e.method == "Page.loadEventFired");
                if loaded {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            // What the page draws after it has asked its storage and its worker.
            tokio::time::sleep(Duration::from_millis(1500)).await;
            self.measure(&session, &target, page, &mut found).await?;
        }
        found.extend(self.errors(&session, &page.file));
        let _ = self.cdp.call("", "Target.closeTarget", json!({"targetId": target})).await;
        Ok(found)
    }

    async fn measure(
        &self,
        session: &str,
        frame: &str,
        page: &ExtensionPage,
        found: &mut Vec<Finding>,
    ) -> anyhow::Result<()> {
        let world = self.cdp.call(session, "Page.createIsolatedWorld", json!({"frameId": frame, "worldName": "t3pt"})).await?;
        let world = world["executionContextId"].as_u64().unwrap_or(0);
        let run = |expression: String| {
            json!({"expression": expression, "contextId": world, "awaitPromise": true, "returnByValue": true})
        };
        evaluate::<Value>(&self.cdp, session, "Runtime.evaluate", run(format!("{PROBE};0"))).await?;
        let read: Page = evaluate(&self.cdp, session, "Runtime.evaluate", run("t3pt.read()".into())).await?;
        if read.wide.page > read.wide.screen + 1.0 {
            found.push(finding(
                "EXT-104",
                Severity::Medium,
                &page.file,
                format!(
                    "The {} is {} pixels wide in a window of {}, so it scrolls sideways",
                    page.kind, read.wide.page, read.wide.screen
                ),
            ));
        }
        let tree = self.cdp.call(session, "Accessibility.getFullAXTree", json!({})).await?;
        for (role, node) in nameless_nodes(&tree).into_iter().take(10) {
            let object = self
                .cdp
                .call(session, "DOM.resolveNode", json!({"backendNodeId": node, "executionContextId": world}))
                .await?;
            let params = json!({"functionDeclaration": "function () { return t3pt.describe(this); }",
                "objectId": object["object"]["objectId"], "returnByValue": true});
            let about: Element = evaluate(&self.cdp, session, "Runtime.callFunctionOn", params).await?;
            found.push(finding(
                "EXT-103",
                Severity::Medium,
                &page.file,
                format!("A {role} has no name for a screen reader: {}", cap(&about.open, 160)),
            ));
        }
        Ok(())
    }
}

/// Reads the folder, loads it into a browser and looks at each of its pages.
pub async fn audit(dir: &Path, options: &Options) -> anyhow::Result<Report> {
    let dir = dir.canonicalize().with_context(|| format!("no extension folder at {}", dir.display()))?;
    let text = std::fs::read_to_string(dir.join("manifest.json"))
        .with_context(|| format!("{} has no manifest.json", dir.display()))?;
    let manifest: Value = serde_json::from_str(&text).context("manifest.json is not valid JSON")?;
    let name = manifest["name"].as_str().unwrap_or("");
    let translated = message_name(name)
        .and_then(|key| messages(&dir, &manifest).into_iter().find(|(k, _)| *k == key.to_lowercase()));
    let mut report = Report {
        name: translated.map_or_else(|| name.to_string(), |(_, message)| message),
        version: manifest["version"].as_str().unwrap_or("").to_string(),
        pages: pages(&dir, &manifest),
        findings: check_manifest(&dir, &manifest),
    };
    let mut browser = Browser::launch(options).await?;
    let loaded = browser
        .cdp
        .call_within(Duration::from_secs(30), "", "Extensions.loadUnpacked", json!({"path": dir}))
        .await
        .context("the browser would not load the extension; it needs Chrome or Chromium 129 or newer")?;
    let id = loaded["id"].as_str().context("the browser gave the extension no id")?.to_string();

    if manifest["background"]["service_worker"].is_string() {
        match browser.worker(&id).await? {
            Some(target) => {
                let session = browser.attach(&target).await?;
                // Turning these on replays what the worker has already printed and thrown.
                browser.cdp.call(&session, "Runtime.enable", json!({})).await?;
                tokio::time::sleep(Duration::from_millis(1000)).await;
                report.findings.extend(browser.errors(&session, "background worker"));
            }
            None => report.findings.push(finding(
                "EXT-105",
                Severity::High,
                "background worker",
                "The service worker did not start",
            )),
        }
    }
    for page in report.pages.clone() {
        report.findings.extend(browser.look(&id, &page).await?);
    }
    let _ = browser.cdp.call("", "Browser.close", json!({})).await;
    let _ = tokio::time::timeout(Duration::from_secs(5), browser.child.wait()).await;
    report.findings.sort_by(|a, b| b.severity.cmp(&a.severity).then_with(|| a.check.cmp(b.check)));
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (name, content) in files {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }
        dir
    }

    #[test]
    fn declared_pages_come_first_at_the_size_they_are_shown() {
        let dir = folder(&[("popup.html", ""), ("panel.html", ""), ("welcome.html", ""), ("devtools.html", "")]);
        let manifest = json!({
            "action": {"default_popup": "popup.html"},
            "side_panel": {"default_path": "/panel.html?from=toolbar"},
            "devtools_page": "devtools.html"
        });
        let found: Vec<(&str, String, u32)> =
            pages(dir.path(), &manifest).into_iter().map(|p| (p.kind, p.file, p.width)).collect();
        assert_eq!(
            found,
            [
                ("popup", "popup.html".to_string(), 400),
                ("side panel", "panel.html".to_string(), 360),
                ("page", "welcome.html".to_string(), 1280),
            ]
        );
    }

    #[test]
    fn a_manifest_that_asks_too_much_and_names_what_it_lacks_is_reported() {
        let dir = folder(&[
            ("popup.html", r#"<script src="https://cdn.example.com/a.js"></script>"#),
            ("_locales/en/messages.json", r#"{"appName": {"message": "A"}}"#),
        ]);
        let manifest = json!({
            "manifest_version": 2,
            "name": "__MSG_appName__",
            "description": "__MSG_about__",
            "default_locale": "en",
            "permissions": ["<all_urls>"],
            "content_security_policy": "script-src 'self' 'unsafe-eval'; object-src 'self'",
            "background": {"service_worker": "worker.js"},
            "browser_action": {"default_popup": "popup.html"},
            "web_accessible_resources": ["inject.js"]
        });
        let checks: Vec<&str> = check_manifest(dir.path(), &manifest).iter().map(|f| f.check).collect();
        assert_eq!(
            checks,
            ["EXT-001", "EXT-002", "EXT-003", "EXT-004", "EXT-005", "EXT-006", "EXT-007", "EXT-008"]
        );
    }

    #[test]
    fn a_modest_manifest_is_not_reported() {
        let dir = folder(&[("popup.html", "<p>ok</p>"), ("icon.png", "x"), ("worker.js", "")]);
        let manifest = json!({
            "manifest_version": 3,
            "name": "Small",
            "permissions": ["storage"],
            "icons": {"128": "icon.png"},
            "background": {"service_worker": "worker.js"},
            "action": {"default_popup": "popup.html"},
            "web_accessible_resources": [{"resources": ["icon.png"], "matches": ["https://example.com/*"]}]
        });
        assert_eq!(check_manifest(dir.path(), &manifest), []);
    }

    /// Needs Chrome: `cargo test -p t3rnel-power-testing-audit -- --ignored extension`.
    #[tokio::test]
    #[ignore]
    async fn extension_pages_are_opened_and_their_faults_found() {
        let dir = folder(&[
            (
                "manifest.json",
                r#"{"manifest_version":3,"name":"Faulty","version":"1.0","icons":{"128":"icon.png"},
                    "background":{"service_worker":"worker.js"},"action":{"default_popup":"popup.html"}}"#,
            ),
            ("icon.png", "x"),
            ("worker.js", "console.error('the worker is unhappy');"),
            ("popup.html", r#"<!doctype html><body style="width:900px"><button></button><script src="popup.js"></script>"#),
            ("popup.js", "window.confirm('stay?'); throw new Error('popup broke');"),
        ]);
        let chrome = crate::browser::find_chrome().expect("Chrome or Chromium");
        let report = audit(dir.path(), &Options { chrome, headed: false }).await.unwrap();
        let said = |check: &str, text: &str| report.findings.iter().any(|f| f.check == check && f.detail.contains(text));
        assert!(said("EXT-102", "popup broke"), "{:?}", report.findings);
        assert!(said("EXT-102", "the worker is unhappy"), "{:?}", report.findings);
        assert!(said("EXT-103", "button"), "{:?}", report.findings);
        assert!(said("EXT-104", "sideways"), "{:?}", report.findings);
    }
}
