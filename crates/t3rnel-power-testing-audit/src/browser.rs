//! One Chrome for one audit: a new profile in a temporary directory, the sandbox on, and every request it wants to
//! make checked before it leaves.

use crate::address::{Guard, Refusal};
use crate::cdp::{Cdp, CdpError, Event};
use crate::facts::{Element, FoundKey, Load, Nameless, Page, PaleText, Rect, Screen, Speed};
use crate::judge::contrast;
use crate::loadlog::LoadLog;
use crate::site::Site;
use anyhow::Context;
use base64::Engine;
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::process::{Child, Command};
use tokio::sync::mpsc;
use url::Url;

pub(crate) const PROBE: &str = include_str!("probe.js");
pub const MAX_PICTURE: usize = 200_000;
/// A page may send its visitor on this many times before we stop following.
const MAX_MOVES: usize = 4;

/// Tells which colour a small picture mostly has, and how far any of its pixels stands out from that colour.
const LAB: &str = r"async (b64) => {
  const bytes = Uint8Array.from(atob(b64), (c) => c.charCodeAt(0));
  const image = await createImageBitmap(new Blob([bytes], { type: 'image/png' }));
  const g = new OffscreenCanvas(image.width, image.height).getContext('2d');
  g.drawImage(image, 0, 0);
  const d = g.getImageData(0, 0, image.width, image.height).data;
  const seen = new Map();
  for (let i = 0; i < d.length; i += 4) {
    const k = (d[i] << 16) | (d[i + 1] << 8) | d[i + 2];
    seen.set(k, (seen.get(k) ?? 0) + 1);
  }
  let top = 0, most = 0;
  for (const [k, n] of seen) if (n > most) { most = n; top = k; }
  const light = (k) => [k >> 16, (k >> 8) & 255, k & 255].map((v) => v / 255)
    .map((v) => (v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4)).reduce((s, v, i) => s + v * [0.2126, 0.7152, 0.0722][i], 0);
  const a = light(top);
  let strongest = 1;
  for (const k of seen.keys()) { const b = light(k); strongest = Math.max(strongest, (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05)); }
  return { ground: [top >> 16, (top >> 8) & 255, top & 255], share: most / (d.length / 4), strongest };
}";

#[derive(Debug, thiserror::Error)]
pub enum OpenError {
    #[error(transparent)]
    Browser(#[from] CdpError),
    /// Chrome's own network error, such as `net::ERR_CERT_DATE_INVALID`.
    #[error("{0}")]
    Net(String),
    #[error("{0}")]
    Refused(Refusal),
    /// The page wanted to take us to another site.
    #[error("the page leads to another site")]
    Elsewhere,
    #[error("not a web page")]
    NotAPage,
}

impl OpenError {
    pub fn browser_is_gone(&self) -> bool {
        matches!(self, Self::Browser(CdpError::Gone))
    }
}

/// Where Chrome is when nobody says so.
pub fn find_chrome() -> Option<PathBuf> {
    if let Some(given) = std::env::var_os("T3PT_AUDIT_CHROME") {
        return Some(given.into());
    }
    let names = ["google-chrome-stable", "google-chrome", "chromium", "chromium-browser", "chrome"];
    let path = std::env::var_os("PATH")?;
    names.iter().find_map(|n| std::env::split_paths(&path).map(|d| d.join(n)).find(|p| p.is_file()))
}

struct Current {
    log: LoadLog,
    /// None while the first page is opened: that one may lead to the site's real address.
    site: Option<Site>,
    /// Where the server has brought us so far.
    arrived: Option<Site>,
    refused: Option<Refusal>,
}

type State = Arc<Mutex<Option<Current>>>;

pub struct Browser {
    cdp: Cdp,
    child: Child,
    profile: Option<tempfile::TempDir>,
    state: State,
    guard: Guard,
    user_agent: String,
    major: String,
    lab: String,
    tab: Option<Tab>,
    /// Files already read and found to hold no keys.
    clean_files: HashSet<String>,
}

#[derive(Clone)]
struct Tab {
    session: String,
    target: String,
    context: String,
    /// The isolated world our own script runs in.
    world: u64,
}

fn chrome_arguments(profile: &Path, guard: &Guard) -> Vec<String> {
    let mut args: Vec<String> = [
        "--headless=new",
        "--remote-debugging-pipe",
        "--no-first-run",
        "--no-default-browser-check",
        "--disable-background-networking",
        "--disable-component-update",
        "--disable-client-side-phishing-detection",
        "--disable-default-apps",
        "--disable-domain-reliability",
        "--disable-extensions",
        "--disable-sync",
        "--disable-breakpad",
        "--disable-crash-reporter",
        "--metrics-recording-only",
        "--dns-prefetch-disable",
        "--disable-quic",
        // `Fetch` does not see web sockets, so their addresses cannot be judged, and Chrome's own block list does not stop
        // them. They get a proxy that is not there; everything else goes straight to the site.
        "--proxy-server=http=direct://;https=direct://;socks=socks5://127.0.0.1:1",
        "--proxy-bypass-list=<-loopback>",
        "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
        "--disable-features=Translate,OptimizationHints,MediaRouter,HttpsUpgrades,HttpsFirstBalancedModeAutoEnable,AutofillServerCommunication",
        "--password-store=basic",
        "--mute-audio",
        "--hide-scrollbars",
        "--noerrdialogs",
        "--renderer-process-limit=3",
        "--lang=en-US",
        "--window-size=1366,850",
    ]
    .map(String::from)
    .to_vec();
    args.push(format!("--user-data-dir={}", profile.display()));
    args.extend(guard.policy().chrome_flags());
    args.push("about:blank".into());
    args
}

impl Browser {
    pub async fn launch(chrome: &Path, guard: Guard, user_agent: Option<&str>) -> anyhow::Result<Self> {
        let profile = tempfile::Builder::new().prefix("t3pt-audit-").tempdir().context("no temporary directory")?;
        // Chrome reads commands on file descriptor 3 and answers on 4. The shell puts our two pipes there, so
        // that this program needs no unsafe code. Chrome gets none of our environment: it holds the worker's key.
        let mut child = Command::new("/bin/sh")
            .arg("-c")
            .arg(r#"exec "$@" 3<&0 4>&1 0</dev/null 1>/dev/null"#)
            .arg("sh")
            .arg(chrome)
            .args(chrome_arguments(profile.path(), &guard))
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("LANG", "C.UTF-8")
            .env("HOME", profile.path())
            .env("TMPDIR", profile.path())
            .env("XDG_CONFIG_HOME", profile.path())
            .env("XDG_CACHE_HOME", profile.path())
            .env("DBUS_SESSION_BUS_ADDRESS", "disabled:")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .process_group(0)
            .kill_on_drop(true)
            .spawn()
            .context("could not start the browser")?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            anyhow::bail!("could not reach the browser");
        };
        let (cdp, events) = Cdp::connect(stdin, stdout);
        let state: State = Arc::default();
        tokio::spawn(route(cdp.clone(), events, state.clone(), guard.clone()));
        let started = Self::prepare(&cdp).await;
        let (version, lab) = match started {
            Ok(v) => v,
            Err(e) => {
                end_group(&mut child).await;
                return Err(e).with_context(|| format!("{} did not start", chrome.display()));
            }
        };
        let major = version.split('/').nth(1).and_then(|v| v.split('.').next()).unwrap_or("150").to_string();
        let user_agent = user_agent.unwrap_or_default().to_string();
        Ok(Self {
            cdp, child, profile: Some(profile), state, guard, user_agent, major, lab,
            tab: None,
            clean_files: HashSet::new(),
        })
    }

    async fn prepare(cdp: &Cdp) -> Result<(String, String), CdpError> {
        let start = Duration::from_secs(40);
        let version = cdp.call_within(start, "", "Browser.getVersion", json!({})).await?;
        // Every request of every page, frame and worker stops here until `route` has judged its address.
        cdp.call("", "Fetch.enable", json!({"patterns": [{"urlPattern": "*"}]})).await?;
        cdp.call("", "Target.setDiscoverTargets", json!({"discover": true})).await?;
        cdp.call("", "Browser.setDownloadBehavior", json!({"behavior": "deny"})).await?;
        let lab = cdp.call("", "Target.createTarget", json!({"url": "about:blank"})).await?;
        let lab = cdp
            .call("", "Target.attachToTarget", json!({"targetId": lab["targetId"], "flatten": true}))
            .await?;
        Ok((
            version["product"].as_str().unwrap_or("").to_string(),
            lab["sessionId"].as_str().unwrap_or("").to_string(),
        ))
    }

    /// The user agent for a screen: an honest name after the usual browser words, without which many sites send
    /// something other than what their visitors get.
    fn agent(&self, screen: Screen) -> String {
        if !self.user_agent.is_empty() {
            return self.user_agent.clone();
        }
        user_agent(&self.major, screen)
    }

    pub async fn open(
        &mut self,
        url: &Url,
        screen: Screen,
        site: Option<&Site>,
        patience: Duration,
    ) -> Result<Load, OpenError> {
        self.close_tab().await;
        self.guard.check(url).await.map_err(OpenError::Refused)?;
        let deadline = Instant::now() + patience;
        let tab = self.new_tab(screen, site).await?;
        self.tab = Some(tab.clone());
        let session = tab.session.as_str();
        let went = self
            .cdp
            .call_within(patience, session, "Page.navigate", json!({"url": url.as_str()}))
            .await;
        if let Some(why) = self.stopped(&went) {
            return Err(why);
        }
        let went = went?;
        let error = went["errorText"].as_str().unwrap_or("").to_string();
        let no_body = error == "net::ERR_HTTP_RESPONSE_CODE_FAILURE";
        if !error.is_empty() && !no_body {
            return Err(OpenError::Net(error));
        }
        self.settle(deadline).await?;
        if let Some(why) = self.stopped(&Ok(Value::Null)) {
            return Err(why);
        }
        let (status, mime) = self.with_log(|l| l.main().map(|m| (m.status, m.mime.clone()))).flatten().unwrap_or_default();
        if !no_body && !mime.is_empty() && !mime.contains("html") {
            return Err(OpenError::NotAPage);
        }
        let (page, speed) = if no_body {
            (Page { url: url.to_string(), ..Page::default() }, Speed::default())
        } else {
            match self.measure().await {
                // The page moved on by itself while it was being measured.
                Err(CdpError::Refused(_)) => {
                    self.settle(deadline.max(Instant::now() + Duration::from_secs(5))).await?;
                    self.measure().await?
                }
                other => other?,
            }
        };
        let final_url = Url::parse(&page.url).unwrap_or_else(|_| url.clone());
        let own = Site::new(&final_url);
        let mut load = Load {
            url: final_url,
            screen,
            status,
            headers: HashMap::new(),
            nameless: vec![],
            pale: vec![],
            keys: vec![],
            requests: vec![],
            errors: vec![],
            mixed: vec![],
            certificate: None,
            page,
            speed,
        };
        if !no_body && status < 400 {
            load.nameless = self.nameless().await?;
            load.pale = self.pale_text(&load.page).await?;
            load.keys = self.keys(&own).await;
        }
        if let Some(why) = self.stopped(&Ok(Value::Null)) {
            return Err(why);
        }
        self.with_log(|l| {
            load.requests = l.all_requests();
            load.errors = l.errors.clone();
            load.mixed = l.mixed.clone();
            load.certificate = l.certificate.clone();
            load.headers = l.main().map(|m| m.headers.clone()).unwrap_or_default();
        });
        Ok(load)
    }

    fn with_log<T>(&self, f: impl FnOnce(&LoadLog) -> T) -> Option<T> {
        self.state.lock().unwrap().as_ref().map(|c| f(&c.log))
    }

    /// A reason why this page must not be used, whatever the browser itself says about it.
    fn stopped(&self, went: &Result<Value, CdpError>) -> Option<OpenError> {
        let state = self.state.lock().unwrap();
        let current = state.as_ref()?;
        let failed = went.as_ref().map(|v| v["errorText"].is_string()).unwrap_or(true);
        if current.log.went_inside {
            return Some(OpenError::Refused(Refusal::NotPublic));
        }
        if current.log.crashed {
            return Some(OpenError::Net("the page crashed".into()));
        }
        if failed {
            if let Some(refusal) = current.refused {
                return Some(OpenError::Refused(refusal));
            }
            if current.log.sent_away_to.is_some() {
                return Some(OpenError::Elsewhere);
            }
        }
        None
    }

    async fn new_tab(&self, screen: Screen, site: Option<&Site>) -> Result<Tab, CdpError> {
        // A context of its own: every load meets the site the way a new visitor does.
        let context = self.cdp.call("", "Target.createBrowserContext", json!({})).await?;
        let context = context["browserContextId"].as_str().unwrap_or("").to_string();
        self.cdp
            .call("", "Browser.setDownloadBehavior", json!({"behavior": "deny", "browserContextId": context}))
            .await?;
        let target = self
            .cdp
            .call("", "Target.createTarget", json!({"url": "about:blank", "browserContextId": context, "newWindow": true}))
            .await?;
        let target = target["targetId"].as_str().unwrap_or("").to_string();
        let session = self
            .cdp
            .call("", "Target.attachToTarget", json!({"targetId": target, "flatten": true}))
            .await?;
        let session = session["sessionId"].as_str().unwrap_or("").to_string();
        *self.state.lock().unwrap() =
            Some(Current { log: LoadLog::new(&session, &target), site: site.cloned(), arrived: None, refused: None });
        let (width, height, scale, phone) = match screen {
            Screen::Desktop => (1366, 850, 1, false),
            Screen::Phone => (390, 844, 2, true),
        };
        for (method, params) in [
            ("Page.enable", json!({})),
            ("Runtime.enable", json!({})),
            ("Audits.enable", json!({})),
            ("Network.enable", json!({"maxTotalBufferSize": 40_000_000, "maxResourceBufferSize": 6_000_000})),
            ("Network.setBypassServiceWorker", json!({"bypass": true})),
            ("Page.addScriptToEvaluateOnNewDocument", json!({"source": "for (const n of ['RTCPeerConnection','webkitRTCPeerConnection','WebTransport']) delete globalThis[n];"})),
            ("Emulation.setDeviceMetricsOverride", json!({"width": width, "height": height, "deviceScaleFactor": scale, "mobile": phone})),
            ("Emulation.setTouchEmulationEnabled", json!({"enabled": phone})),
            ("Emulation.setUserAgentOverride", json!({"userAgent": self.agent(screen), "acceptLanguage": "en-US,en"})),
            ("Emulation.setFocusEmulationEnabled", json!({"enabled": true})),
            ("Target.setAutoAttach", json!({"autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true})),
        ] {
            self.cdp.call(&session, method, params).await?;
        }
        Ok(Tab { session, target, context, world: 0 })
    }

    /// Waits until the page is loaded and has been quiet for a moment. False when it did not get there in time.
    async fn settle(&self, deadline: Instant) -> Result<bool, CdpError> {
        let mut loaded_at = None;
        loop {
            let Some((loaded, quiet, crashed)) = self.with_log(|l| (l.loaded, l.quiet_for(), l.crashed)) else {
                return Err(CdpError::Gone);
            };
            if crashed {
                return Ok(false);
            }
            if loaded && loaded_at.is_none() {
                loaded_at = Some(Instant::now());
            }
            let after = loaded_at.map(|t| t.elapsed()).unwrap_or_default();
            if after > Duration::from_millis(1200) && (quiet > Duration::from_millis(600) || after > Duration::from_secs(5)) {
                return Ok(true);
            }
            if Instant::now() > deadline {
                return Ok(false);
            }
            // Also notices a browser that died, because nothing would tell us otherwise.
            tokio::time::sleep(Duration::from_millis(100)).await;
            if self.cdp.is_closed() {
                return Err(CdpError::Gone);
            }
        }
    }

    async fn measure(&mut self) -> Result<(Page, Speed), CdpError> {
        let Some(tab) = self.tab.as_mut() else { return Err(CdpError::Gone) };
        let world = self
            .cdp
            .call(&tab.session, "Page.createIsolatedWorld", json!({"frameId": tab.target, "worldName": "t3pt"}))
            .await?;
        tab.world = world["executionContextId"].as_u64().unwrap_or(0);
        self.run::<Value>(&format!("{PROBE};0")).await?;
        let speed = self.run("t3pt.speed()").await?;
        self.run::<Value>("t3pt.scrollThrough()").await?;
        let quiet_by = Instant::now() + Duration::from_secs(3);
        while Instant::now() < quiet_by && self.with_log(|l| l.quiet_for() < Duration::from_millis(400)).unwrap_or(false) {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Ok((self.run("t3pt.read()").await?, speed))
    }

    /// Runs our own script in the isolated world and gives back what it returns.
    async fn run<T: DeserializeOwned + Default>(&self, expression: &str) -> Result<T, CdpError> {
        let Some(tab) = &self.tab else { return Err(CdpError::Gone) };
        let params = json!({"expression": expression, "contextId": tab.world, "awaitPromise": true, "returnByValue": true});
        evaluate(&self.cdp, &tab.session, "Runtime.evaluate", params).await
    }

    /// Form fields, buttons and links for which Chrome itself, asked the way a screen reader asks, has no name.
    async fn nameless(&self) -> Result<Vec<Nameless>, CdpError> {
        let Some(tab) = &self.tab else { return Ok(vec![]) };
        let tree = match self.cdp.call(&tab.session, "Accessibility.getFullAXTree", json!({})).await {
            Ok(tree) => tree,
            Err(CdpError::Gone) => return Err(CdpError::Gone),
            Err(_) => return Ok(vec![]),
        };
        let mut found = Vec::new();
        for (role, node) in nameless_nodes(&tree).into_iter().take(60) {
            let object = self
                .cdp
                .call(&tab.session, "DOM.resolveNode", json!({"backendNodeId": node, "executionContextId": tab.world}))
                .await;
            let Ok(object) = object else { continue };
            let params = json!({"functionDeclaration": "function () { return t3pt.describe(this); }",
                "objectId": object["object"]["objectId"], "returnByValue": true});
            if let Ok(about) = evaluate::<Element>(&self.cdp, &tab.session, "Runtime.callFunctionOn", params).await {
                found.push(Nameless { role, about });
            }
        }
        Ok(found)
    }

    /// Text that is too pale by its styles, and is as pale in the pixels on the screen.
    async fn pale_text(&self, page: &Page) -> Result<Vec<PaleText>, CdpError> {
        let Some(tab) = &self.tab else { return Ok(vec![]) };
        let mut found: Vec<PaleText> = Vec::new();
        let mut tried = 0;
        for (pale, samples) in contrast::candidates(&page.styles).into_iter().take(8) {
            for about in samples {
                if tried >= 16 {
                    return Ok(found);
                }
                tried += 1;
                let place: Option<Rect> = self.run(&format!("t3pt.show({})", json!(about.path))).await?;
                let Some(at) = place else { continue };
                let clip = json!({"x": at.x, "y": at.y, "width": at.w, "height": at.h, "scale": 1});
                let shot = self
                    .cdp
                    .call(&tab.session, "Page.captureScreenshot", json!({"format": "png", "clip": clip}))
                    .await;
                let Ok(shot) = shot else { continue };
                let look = json!({"expression": format!("({LAB})({})", shot["data"]), "awaitPromise": true, "returnByValue": true});
                let Ok(pixels) = evaluate::<contrast::Pixels>(&self.cdp, &self.lab, "Runtime.evaluate", look).await else { continue };
                if contrast::agrees(&pale, &pixels) {
                    found.push(PaleText { about: about.clone(), ..pale.clone() });
                }
            }
        }
        Ok(found)
    }

    /// Keys in the page's own HTML and in the scripts the site itself serves.
    async fn keys(&mut self, site: &Site) -> Vec<FoundKey> {
        let Some(tab) = self.tab.clone() else { return vec![] };
        let files: Vec<(String, String, bool)> = self
            .with_log(|l| {
                let main = l.main().map(|m| m.id.clone());
                let ours = |r: &&crate::loadlog::Request| {
                    r.status == 200 && r.done && r.unpacked < 3_000_000
                        && (main.as_ref() == Some(&r.id) || (r.kind == "Script" && site.owns(&r.url)))
                };
                l.requests.iter().filter(ours).map(|r| (r.id.clone(), r.url.clone(), main.as_ref() == Some(&r.id))).collect()
            })
            .unwrap_or_default();
        let mut found = Vec::new();
        for (id, url, is_page) in files.into_iter().take(25) {
            if self.clean_files.contains(&url) {
                continue;
            }
            let Ok(body) = self.cdp.call(&tab.session, "Network.getResponseBody", json!({"requestId": id})).await else { continue };
            let source = body["body"].as_str().unwrap_or("");
            let hits = crate::text::find_keys(source);
            if hits.is_empty() && !is_page {
                self.clean_files.insert(url);
                continue;
            }
            found.extend(hits.into_iter().map(|hit| FoundKey { hit, file: url.clone() }));
        }
        found
    }

    /// A JPEG of what is on the screen, with the element outlined. `edge` also shows where a phone's screen ends and
    /// what lies beyond it.
    pub async fn picture(&self, element: Option<&Element>, edge: Option<(f64, f64)>) -> Option<Vec<u8>> {
        let tab = self.tab.as_ref()?;
        let mut clip = Value::Null;
        if let Some(element) = element {
            let line = edge.map(|(screen, _)| screen).unwrap_or(0.0);
            let view: Option<Rect> = self.run(&format!("t3pt.outline({}, {line})", json!(element.path))).await.ok()?;
            let view = view?;
            if let Some((screen, page)) = edge {
                clip = json!({"x": 0, "y": view.y, "width": page.min(screen * 2.2), "height": view.h, "scale": 1});
            }
        }
        let mut picture = None;
        for (quality, scale) in [(75, 1.0), (50, 1.0), (45, 0.6), (30, 0.4)] {
            let mut params = json!({"format": "jpeg", "quality": quality, "optimizeForSpeed": false});
            if !clip.is_null() {
                clip["scale"] = scale.into();
                params["clip"] = clip.clone();
                params["captureBeyondViewport"] = true.into();
            }
            let Ok(shot) = self.cdp.call(&tab.session, "Page.captureScreenshot", params).await else { break };
            let bytes = base64::engine::general_purpose::STANDARD.decode(shot["data"].as_str().unwrap_or("")).unwrap_or_default();
            if !bytes.is_empty() && bytes.len() <= MAX_PICTURE {
                picture = Some(bytes);
                break;
            }
        }
        let _ = self.run::<Value>("t3pt.clear()").await;
        picture
    }

    /// What the certificate of an address says when Chrome will not open the page because of it.
    pub async fn certificate(&mut self, url: &Url) -> Option<crate::loadlog::Certificate> {
        self.close_tab().await;
        let tab = self.new_tab(Screen::Desktop, None).await.ok()?;
        self.tab = Some(tab.clone());
        self.cdp.call(&tab.session, "Security.setIgnoreCertificateErrors", json!({"ignore": true})).await.ok()?;
        self.cdp.call(&tab.session, "Page.navigate", json!({"url": url.as_str()})).await.ok()?;
        self.with_log(|l| l.certificate.clone()).flatten()
    }

    async fn close_tab(&mut self) {
        self.state.lock().unwrap().take();
        if let Some(tab) = self.tab.take() {
            let _ = self.cdp.call("", "Target.closeTarget", json!({"targetId": tab.target})).await;
            self.cdp.tell("", "Target.disposeBrowserContext", json!({"browserContextId": tab.context}));
        }
    }

    pub async fn close(mut self) {
        let _ = self.cdp.call_within(Duration::from_secs(3), "", "Browser.close", json!({})).await;
        end_group(&mut self.child).await;
        if let Some(profile) = self.profile.take() {
            let _ = profile.close();
        }
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        // The normal way out is `close`. When the audit was cut short, its whole process group still goes.
        if let Some(pid) = self.child.id() {
            let _ = std::process::Command::new("kill").args(["-KILL", "--", &format!("-{pid}")]).status();
        }
    }
}

/// Ends Chrome and every process it started.
async fn end_group(child: &mut Child) {
    let group = child.id();
    if tokio::time::timeout(Duration::from_secs(3), child.wait()).await.is_ok() {
        return;
    }
    if let Some(pid) = group {
        let _ = Command::new("kill").args(["-KILL", "--", &format!("-{pid}")]).status().await;
    }
    let _ = child.wait().await;
}

pub fn user_agent(major: &str, screen: Screen) -> String {
    let (system, mobile) = match screen {
        Screen::Desktop => ("X11; Linux x86_64", ""),
        Screen::Phone => ("Linux; Android 10; K", " Mobile"),
    };
    format!(
        "Mozilla/5.0 ({system}) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{major}.0.0.0{mobile} Safari/537.36 {}",
        crate::PRODUCT
    )
}

pub(crate) async fn evaluate<T: DeserializeOwned + Default>(cdp: &Cdp, session: &str, method: &str, params: Value) -> Result<T, CdpError> {
    let mut answer = cdp.call_within(Duration::from_secs(20), session, method, params).await?;
    if let Some(e) = answer.get("exceptionDetails") {
        let why = e["exception"]["description"].as_str().or(e["text"].as_str()).unwrap_or("script error");
        return Err(CdpError::Refused(crate::text::cap(why, 300)));
    }
    let value = answer["result"]["value"].take();
    if value.is_null() {
        return Ok(T::default());
    }
    serde_json::from_value(value).map_err(|e| CdpError::Refused(e.to_string()))
}

/// Role and DOM node of every control that has no name in Chrome's accessibility tree.
pub(crate) fn nameless_nodes(tree: &Value) -> Vec<(String, u64)> {
    const ROLES: &[&str] = &[
        "button", "link", "textbox", "searchbox", "combobox", "checkbox", "radio", "listbox", "spinbutton", "slider", "switch",
    ];
    let nodes = tree["nodes"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    nodes
        .iter()
        .filter(|n| n["ignored"] != true)
        .filter_map(|n| {
            let role = n["role"]["value"].as_str().map(str::to_lowercase)?;
            let named = n["name"]["value"].as_str().is_some_and(|v| !crate::text::clean(v).is_empty());
            (ROLES.contains(&role.as_str()) && !named).then_some((role, n["backendDOMNodeId"].as_u64()?))
        })
        .collect()
}

/// Handles what Chrome tells us, for as long as it runs.
async fn route(cdp: Cdp, mut events: mpsc::UnboundedReceiver<Event>, state: State, guard: Guard) {
    while let Some(e) = events.recv().await {
        match e.method.as_str() {
            "Fetch.requestPaused" => {
                tokio::spawn(judge_request(cdp.clone(), e, state.clone(), guard.clone()));
            }
            "Target.attachedToTarget" if !e.session.is_empty() => {
                // A frame of another site, or a worker, held until it has the same limits as the page.
                let child = e.params["sessionId"].as_str().unwrap_or("").to_string();
                cdp.tell(&child, "Network.enable", json!({"maxTotalBufferSize": 0}));
                cdp.tell(&child, "Target.setAutoAttach", json!({"autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true}));
                cdp.tell(&child, "Runtime.runIfWaitingForDebugger", json!({}));
            }
            "Target.targetCreated" => {
                // A window the page opened by itself.
                let t = &e.params["targetInfo"];
                if t["type"] == "page" && t["openerId"].is_string() {
                    cdp.tell("", "Target.closeTarget", json!({"targetId": t["targetId"]}));
                }
            }
            "Page.javascriptDialogOpening" => {
                let leave = e.params["type"] == "beforeunload";
                cdp.tell(&e.session, "Page.handleJavaScriptDialog", json!({"accept": leave}));
            }
            method => {
                if let Some(current) = state.lock().unwrap().as_mut() {
                    let own = e.session == current.log.session;
                    let policy = guard.policy();
                    current.log.take(method, &e.params, own, |ip| {
                        ip.trim_matches(['[', ']']).parse().map(|ip| policy.ip_allowed(ip)).unwrap_or(true)
                    });
                }
            }
        }
    }
    state.lock().unwrap().take();
}

async fn judge_request(cdp: Cdp, e: Event, state: State, guard: Guard) {
    let p = &e.params;
    let id = &p["requestId"];
    let address = p["request"]["url"].as_str().unwrap_or("");
    let network_id = p["networkId"].as_str().unwrap_or("");
    let refuse = |why: &str| cdp.tell(&e.session, "Fetch.failRequest", json!({"requestId": id, "errorReason": why}));
    let Ok(url) = Url::parse(address) else {
        return refuse("BlockedByClient");
    };
    if matches!(url.scheme(), "data" | "blob" | "about") {
        return cdp.tell(&e.session, "Fetch.continueRequest", json!({"requestId": id}));
    }
    let is_page = {
        let mut state = state.lock().unwrap();
        let current = state.as_mut();
        let Some(current) = current else { return refuse("Aborted") };
        let is_page = p["resourceType"] == "Document" && p["frameId"] == current.log.main_frame.as_str();
        if is_page && !page_may_go(current, p, &url) {
            current.log.sent_away_to = Some(url.to_string());
            return refuse("Aborted");
        }
        is_page
    };
    match guard.check(&url).await {
        Ok(()) => cdp.tell(&e.session, "Fetch.continueRequest", json!({"requestId": id})),
        Err(refusal) => {
            if let Some(current) = state.lock().unwrap().as_mut() {
                current.log.mark_ours(network_id, address);
                if is_page {
                    current.refused = Some(refusal);
                }
            }
            refuse(if refusal == Refusal::Unknown { "NameNotResolved" } else { "BlockedByClient" });
        }
    }
}

/// The page itself may only go to another page of the same site, and only the way a link does. While the first page is
/// opened, the server may still send us to the site's real address; a script in the page may not.
fn page_may_go(current: &mut Current, p: &Value, url: &Url) -> bool {
    let by_server = !p["redirectedRequestId"].is_null();
    if !by_server {
        current.log.main_requests += 1;
    }
    let known = current.site.as_ref().or(current.arrived.as_ref().filter(|_| !by_server));
    let allowed = p["request"]["method"] == "GET"
        && current.log.main_requests <= MAX_MOVES
        && known.is_none_or(|s| s.has_page(url));
    if allowed {
        current.arrived = Some(Site::new(url));
    }
    allowed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_user_agent_says_who_we_are() {
        for screen in [Screen::Desktop, Screen::Phone] {
            let ua = user_agent("159", screen);
            assert!(ua.contains("t3pt-audit/") && ua.contains("github.com/t3ratech/t3rnel-power-testing"), "{ua}");
        }
    }

    #[test]
    fn chrome_has_no_port_and_keeps_its_sandbox() {
        let args = chrome_arguments(Path::new("/tmp/p"), &Guard::new(crate::AddressPolicy::default()));
        assert!(args.iter().any(|a| a == "--remote-debugging-pipe"));
        assert!(!args.iter().any(|a| a.contains("no-sandbox") || a.contains("debugging-port") || a.contains("host-resolver")));
    }

    #[test]
    fn a_control_is_nameless_only_when_chrome_shows_it_and_has_no_name() {
        let tree = json!({"nodes": [
            {"role": {"value": "button"}, "name": {"value": ""}, "backendDOMNodeId": 1},
            {"role": {"value": "button"}, "name": {"value": "Buy"}, "backendDOMNodeId": 2},
            {"role": {"value": "link"}, "name": {"value": " \u{200b}"}, "backendDOMNodeId": 3},
            {"role": {"value": "textbox"}, "ignored": true, "backendDOMNodeId": 4},
            {"role": {"value": "generic"}, "backendDOMNodeId": 5},
        ]});
        assert_eq!(nameless_nodes(&tree), [("button".to_string(), 1), ("link".to_string(), 3)]);
    }

    fn current(site: Option<&str>) -> Current {
        Current { log: LoadLog::new("s", "F"), site: site.map(|s| Site::new(&Url::parse(s).unwrap())), arrived: None, refused: None }
    }

    #[test]
    fn a_page_cannot_leave_the_site_or_send_a_form() {
        let go = |c: &mut Current, method: &str, to: &str| {
            page_may_go(c, &json!({"request": {"method": method}}), &Url::parse(to).unwrap())
        };
        let mut c = current(Some("https://e.com/"));
        assert!(go(&mut c, "GET", "https://www.e.com/a"));
        assert!(!go(&mut c, "GET", "https://other.com/"));
        assert!(!go(&mut c, "POST", "https://e.com/order"));
        let mut home = current(None);
        let redirect = json!({"redirectedRequestId": "1", "request": {"method": "GET"}});
        assert!(go(&mut home, "GET", "https://e.com/"));
        assert!(page_may_go(&mut home, &redirect, &Url::parse("https://e.org/").unwrap()), "the server gives the real address");
        assert!(go(&mut home, "GET", "https://e.org/1") && !go(&mut home, "GET", "https://other.com/"));
        assert!(go(&mut home, "GET", "https://e.org/2") && !go(&mut home, "GET", "https://e.org/3"), "a page that keeps moving is left alone");
    }
}
