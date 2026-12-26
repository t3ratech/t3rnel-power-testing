//! Gateway-owned wrappers around raw browser/mobile drivers and HTTP harnesses.
//! Downstream crates (`agent`, `journey`, `api`) use only these handles and never drive
//! external targets outside gateway policy, DNS-resolved SSRF checks, or secret redaction.

use crate::broker::{Gateway, GatewayError};
use crate::policy::{validate_resolved_target, ActionRequest};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use t3rnel_power_testing_core::{ActionClass, AgentRole, EnvironmentTag, RunId, Surface, SurfaceId};
use t3rnel_power_testing_drivers::{
    ActResult, BoxedDriver, Capabilities, DriverAction, DriverError, HttpHarness, HttpResponse,
    RequestSpec, SessionSpec, Snapshot, SurfaceDriver,
};
use tokio::sync::Mutex;

/// Notes after every call whether the driver still has its browser or device, also where the
/// caller ignores the error.
struct WatchedDriver {
    inner: BoxedDriver,
    lost: Arc<AtomicBool>,
}

impl WatchedDriver {
    fn note<T>(&self, res: Result<T, DriverError>) -> Result<T, DriverError> {
        match &res {
            Ok(_) | Err(DriverError::Tool(_)) => self.lost.store(false, Ordering::Relaxed),
            Err(e) if e.is_connection_lost() => self.lost.store(true, Ordering::Relaxed),
            Err(_) => {}
        }
        res
    }
}

#[async_trait::async_trait]
impl SurfaceDriver for WatchedDriver {
    fn name(&self) -> &'static str {
        self.inner.name()
    }
    async fn capabilities(&self) -> Capabilities {
        self.inner.capabilities().await
    }
    async fn open(&mut self, session: SessionSpec) -> Result<(), DriverError> {
        self.inner.open(session).await
    }
    async fn snapshot(&mut self) -> Result<Snapshot, DriverError> {
        let res = self.inner.snapshot().await;
        self.note(res)
    }
    async fn act(&mut self, action: DriverAction) -> Result<ActResult, DriverError> {
        let res = self.inner.act(action).await;
        self.note(res)
    }
    async fn close(&mut self) -> Result<(), DriverError> {
        self.lost.store(true, Ordering::Relaxed);
        self.inner.close().await
    }
}

/// Gateway-mediated wrapper owning a `BoxedDriver`. Every action and navigation
/// passes `Gateway::authorize` before reaching the underlying driver.
pub struct GatewayDriverHandle {
    pub surface_id: SurfaceId,
    pub env: EnvironmentTag,
    pub base_url: Option<String>,
    pub run_id: RunId,
    gateway: Arc<Gateway>,
    driver: Mutex<BoxedDriver>,
    lost: Arc<AtomicBool>,
    /// The vault entry this browser is signed in with, as far as the engine knows.
    signed_in_as: Mutex<Option<String>>,
    /// Whether the driver runs page scripts (browsers do, mobile drivers do not).
    can_evaluate: bool,
}

impl GatewayDriverHandle {
    pub async fn open(
        gateway: Arc<Gateway>,
        surface: &Surface,
        run_id: RunId,
        agent: AgentRole,
        driver: BoxedDriver,
        spec: SessionSpec,
    ) -> Result<Self, GatewayError> {
        let initial_target = spec
            .start_url
            .clone()
            .or_else(|| surface.base.clone())
            .unwrap_or_else(|| "internal".into());

        if initial_target != "internal" {
            let req = ActionRequest {
                agent,
                agent_instance: None,
                run_id,
                context_id: None,
                surface: Some(surface.id),
                env: surface.env,
                class: ActionClass::Read,
                tool: "nav".into(),
                target: initial_target.clone(),
                params: json!({ "start_url": initial_target }),
                secret_refs: vec![],
                attestation: None,
            };
            let decision = gateway.authorize(&req).await?;
            if !decision.allow {
                return Err(GatewayError::Denied(
                    decision.reason.unwrap_or_else(|| "surface open denied".into()),
                ));
            }
        }

        let lost = Arc::new(AtomicBool::new(false));
        let mut driver: BoxedDriver = Box::new(WatchedDriver { inner: driver, lost: lost.clone() });
        driver
            .open(spec)
            .await
            .map_err(|e| GatewayError::Driver(e.to_string()))?;
        let can_evaluate = driver.capabilities().await.can_evaluate;

        Ok(Self {
            surface_id: surface.id,
            env: surface.env,
            base_url: surface.base.clone(),
            run_id,
            gateway,
            driver: Mutex::new(driver),
            lost,
            signed_in_as: Mutex::new(None),
            can_evaluate,
        })
    }

    /// Whether the tester's own browser or device is gone: its last call failed because nothing
    /// answered any more, or it was closed. What a task saw since says nothing about the system.
    pub fn connection_lost(&self) -> bool {
        self.lost.load(Ordering::Relaxed)
    }

    pub async fn driver_name(&self) -> &'static str {
        self.driver.lock().await.name()
    }

    pub async fn capabilities(&self) -> Capabilities {
        self.driver.lock().await.capabilities().await
    }

    pub async fn snapshot(&self, agent: AgentRole) -> Result<Snapshot, GatewayError> {
        let target = self.base_url.as_deref().unwrap_or("internal").to_string();
        let req = ActionRequest {
            agent,
            agent_instance: None,
            run_id: self.run_id,
            context_id: None,
            surface: Some(self.surface_id),
            env: self.env,
            class: ActionClass::Read,
            tool: "snapshot".into(),
            target,
            params: json!({}),
            secret_refs: vec![],
            attestation: None,
        };
        let decision = self.gateway.authorize(&req).await?;
        if !decision.allow {
            return Err(GatewayError::Denied(
                decision.reason.unwrap_or_else(|| "snapshot denied".into()),
            ));
        }
        let snap = self
            .driver
            .lock()
            .await
            .snapshot()
            .await
            .map_err(|e| GatewayError::Driver(e.to_string()))?;
        Ok(snap)
    }

    pub async fn act(
        &self,
        agent: AgentRole,
        action: DriverAction,
    ) -> Result<ActResult, GatewayError> {
        let (tool, class, target, secret_refs) = self.classify_driver_action(&action);
        let req = ActionRequest {
            agent,
            agent_instance: None,
            run_id: self.run_id,
            context_id: None,
            surface: Some(self.surface_id),
            env: self.env,
            class,
            tool: tool.to_string(),
            target: target.clone(),
            params: serde_json::to_value(&action).unwrap_or_default(),
            secret_refs,
            attestation: None,
        };
        let decision = self.gateway.authorize(&req).await?;
        if !decision.allow {
            return Err(GatewayError::Denied(
                decision.reason.unwrap_or_else(|| format!("{} denied", tool)),
            ));
        }
        let wall_check = self.can_evaluate.then(|| wall_check_for(&action)).flatten();
        let mut guard = self.driver.lock().await;
        let mut res = guard
            .act(action)
            .await
            .map_err(|e| GatewayError::Driver(e.to_string()))?;
        if let (true, Some(script)) = (res.ok, wall_check) {
            // A terms or consent wall covers the page until accepted; an agent that does not
            // notice it clicks the page underneath and gets nowhere. Accept it the way a
            // person would and say so, so legal checks still know it was there.
            if let Some(note) = wall_note(&accept_walls(&mut guard, script).await) {
                res.notes.push(note);
            }
        }
        Ok(res)
    }

    pub async fn vault_login(
        &self,
        agent: AgentRole,
        entry: &str,
    ) -> Result<Value, GatewayError> {
        let target = self.base_url.as_deref().unwrap_or("internal").to_string();
        let refs = vec![entry.to_string()];
        let req = ActionRequest {
            agent,
            agent_instance: None,
            run_id: self.run_id,
            context_id: None,
            surface: Some(self.surface_id),
            env: self.env,
            class: ActionClass::Write,
            tool: "vault_login".into(),
            target: target.clone(),
            params: json!({ "entry": entry }),
            secret_refs: refs.clone(),
            attestation: None,
        };
        let decision = self.gateway.authorize(&req).await?;
        if !decision.allow {
            return Err(GatewayError::Denied(
                decision.reason.unwrap_or_else(|| "vault_login denied".into()),
            ));
        }

        let resolved = self
            .gateway
            .inject_secrets_for_target(
                &json!({ "raw": format!("$secret:{}", entry) }),
                &refs,
                self.base_url.as_deref(),
            )
            .await?;

        if let Some(raw_secret) = resolved.get("raw").and_then(|v| v.as_str()) {
            if let Ok(parsed) = serde_json::from_str::<Value>(raw_secret) {
                let user = parsed
                    .get("username")
                    .or_else(|| parsed.get("email"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let pass = parsed
                    .get("password")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let login_url = parsed
                    .get("login_url")
                    .and_then(|v| v.as_str())
                    .filter(|u| self.gateway.policy().in_scope(u))
                    .map(str::to_string);
                let mut guard = self.driver.lock().await;
                let drv = &mut *guard;
                let mut steps = Vec::new();
                // Bring up the form the way a person would, with real clicks: accept terms
                // walls, press a sign-in entry button, else open the entry's login page.
                let mut used_login_url = false;
                let mut waits_left = LOGIN_PAGE_EXTRA_WAITS;
                for _ in 0..4 + LOGIN_PAGE_EXTRA_WAITS {
                    let walls = accept_walls(drv, WALLS_AFTER_CLICK_JS).await;
                    if let Some(note) = wall_note(&walls) {
                        steps.push(note);
                    }
                    let prep = page_json(&eval_note(drv, LOGIN_PREPARE_JS).await);
                    if prep["password_field"].as_bool().unwrap_or(false) {
                        steps.push("sign-in form showing".into());
                        break;
                    }
                    if prep["entry"].as_bool().unwrap_or(false) {
                        let clicked = drv.act(DriverAction::Click { reference: tag("login", "entry") }).await;
                        steps.push(format!("pressed sign-in entry button: {}", ok_word(clicked.is_ok())));
                        continue;
                    }
                    match (&login_url, used_login_url) {
                        (Some(url), false) => {
                            used_login_url = true;
                            let nav = drv.act(DriverAction::Navigate { url: url.clone() }).await;
                            steps.push(format!("opened login_url: {}", ok_word(nav.is_ok())));
                        }
                        // The login page is open but shows no form yet: a large app on a slow
                        // connection takes far longer than one wait to start.
                        (Some(_), true) if waits_left > 0 => waits_left -= 1,
                        _ => break,
                    }
                }
                let before = eval_note(drv, LOGIN_STATE_JS).await;
                for (field, value) in [("user", user), ("password", pass)] {
                    if value.is_empty() {
                        steps.push(format!("{field}: no value in vault entry"));
                        continue;
                    }
                    let found = eval_note(drv, &login_focus_js(field)).await;
                    if found.contains("tagged") {
                        // A real click focuses Flutter's input too; then type into the focus.
                        let _ = drv.act(DriverAction::Click { reference: tag("login", field) }).await;
                        let typed = drv
                            .act(DriverAction::Type { reference: None, text: value.to_string() })
                            .await;
                        steps.push(format!("{field}: {}", if typed.is_ok() { "typed" } else { "type failed" }));
                    } else {
                        steps.push(format!("{field}: {}", if found.is_empty() { "no result" } else { found.trim_matches('"') }));
                    }
                }
                // Some forms send nothing until their own terms box is ticked.
                let boxes = page_json(&eval_note(drv, LOGIN_TERMS_JS).await)["boxes"].as_u64().unwrap_or(0);
                for i in 0..boxes {
                    let clicked = drv.act(DriverAction::Click { reference: tag("login", &format!("terms-{i}")) }).await;
                    steps.push(format!("ticked the form's terms box: {}", ok_word(clicked.is_ok())));
                }
                let mut submit = eval_note(drv, LOGIN_SUBMIT_JS).await.trim_matches('"').to_string();
                if submit == "tagged" {
                    let clicked = drv.act(DriverAction::Click { reference: tag("login", "submit") }).await;
                    submit = format!("clicked: {}", ok_word(clicked.is_ok()));
                } else if submit != "requestSubmit" {
                    let _ = drv.act(DriverAction::Press { key: "Enter".into() }).await;
                    submit = format!("{submit}; pressed Enter");
                }
                let after = eval_note(drv, LOGIN_SETTLE_JS).await;
                drop(guard);
                let outcome = login_outcome(entry, &before, &after, &steps, &submit);
                *self.signed_in_as.lock().await = outcome["ok"]
                    .as_bool()
                    .unwrap_or(false)
                    .then(|| entry.to_string());
                return Ok(outcome);
            }
        }

        let res = self
            .driver
            .lock()
            .await
            .act(DriverAction::VaultLogin {
                entry: entry.to_string(),
            })
            .await
            .map_err(|e| GatewayError::Driver(e.to_string()))?;
        let val = serde_json::to_value(&res).unwrap_or_else(|_| json!({ "ok": res.ok }));
        Ok(self.gateway.redact(&val, &refs).await)
    }

    /// Puts this browser in the persona a task runs as before its agent starts: signs out
    /// of a different persona, then signs in with `entry` (None = anonymous). Returns what
    /// changed, or None when the browser already was in that state or cannot run scripts.
    pub async fn ensure_persona(&self, agent: AgentRole, entry: Option<&str>) -> Option<Value> {
        let current = self.signed_in_as.lock().await.clone();
        if current.as_deref() == entry || !self.can_evaluate {
            return None;
        }
        let mut out = json!({ "persona_entry": entry });
        if let Some(prev) = current {
            let mut guard = self.driver.lock().await;
            let drv = &mut *guard;
            let cleared = eval_note(drv, SIGN_OUT_JS).await;
            if let Some(base) = &self.base_url {
                let _ = drv.act(DriverAction::Navigate { url: base.clone() }).await;
            }
            let _ = drv.act(DriverAction::Reload).await;
            drop(guard);
            *self.signed_in_as.lock().await = None;
            out["signed_out_of"] = json!(prev);
            out["sign_out"] = json!(cleared.trim_matches('"'));
        }
        if let Some(entry) = entry {
            out["sign_in"] = match self.vault_login(agent, entry).await {
                Ok(v) => v,
                Err(e) => json!({ "ok": false, "entry": entry, "reason": e.to_string() }),
            };
        }
        Some(out)
    }

    pub async fn close(&self) -> Result<(), GatewayError> {
        self.driver
            .lock()
            .await
            .close()
            .await
            .map_err(|e| GatewayError::Driver(e.to_string()))
    }

    fn classify_driver_action(
        &self,
        action: &DriverAction,
    ) -> (&'static str, ActionClass, String, Vec<String>) {
        let default_target = self.base_url.as_deref().unwrap_or("internal").to_string();
        match action {
            DriverAction::Navigate { url } => ("nav", ActionClass::Read, url.clone(), vec![]),
            DriverAction::Click { .. } | DriverAction::ClickText { .. } | DriverAction::Tap { .. } => {
                ("click", ActionClass::Write, default_target, vec![])
            }
            DriverAction::Fill { .. } => ("fill", ActionClass::Write, default_target, vec![]),
            DriverAction::Type { .. } | DriverAction::InputText { .. } => {
                ("type", ActionClass::Write, default_target, vec![])
            }
            DriverAction::Select { .. } => ("select", ActionClass::Write, default_target, vec![]),
            DriverAction::Press { .. } | DriverAction::KeyEvent { .. } => {
                ("press", ActionClass::Write, default_target, vec![])
            }
            DriverAction::Evaluate { .. } => ("evaluate", ActionClass::Write, default_target, vec![]),
            DriverAction::VaultLogin { entry } => (
                "vault_login",
                ActionClass::Write,
                default_target,
                vec![entry.clone()],
            ),
            DriverAction::Screenshot => ("screenshot", ActionClass::Read, default_target, vec![]),
            DriverAction::Scroll { .. } | DriverAction::Swipe { .. } => {
                ("scroll", ActionClass::Read, default_target, vec![])
            }
            DriverAction::WaitFor { .. } => ("wait_for", ActionClass::Read, default_target, vec![]),
            DriverAction::Back | DriverAction::Forward | DriverAction::Reload => {
                ("nav", ActionClass::Read, default_target, vec![])
            }
            _ => ("snapshot", ActionClass::Write, default_target, vec![]),
        }
    }
}

/// Gateway-mediated HTTP client that checks scope, DNS resolution, secret leakage,
/// and validates every redirect hop against the gateway policy.
#[derive(Clone)]
pub struct GatewayHttpClient {
    gateway: Arc<Gateway>,
    harness: HttpHarness,
}

impl GatewayHttpClient {
    pub fn new(gateway: Arc<Gateway>, default_env: EnvironmentTag) -> Self {
        let gw_for_validator = gateway.clone();
        let validator: t3rnel_power_testing_drivers::UrlValidator = Arc::new(move |url: String| {
            let gw = gw_for_validator.clone();
            Box::pin(async move {
                if !gw.policy().in_scope(&url) {
                    return Err(format!("URL '{}' is outside gateway scope", url));
                }
                validate_resolved_target(
                    &url,
                    default_env,
                    gw.policy().raw.block_private_ips_on_non_local,
                )
                .await
            })
        });
        Self {
            gateway,
            harness: HttpHarness::new().with_validator(validator),
        }
    }

    pub fn raw_harness(&self) -> &HttpHarness {
        &self.harness
    }

    pub async fn seed_cookies(&self, persona: &str, cookies: &[(String, String, String)]) {
        self.harness.seed_cookies(persona, cookies).await;
    }

    pub async fn send(
        &self,
        agent: AgentRole,
        run_id: RunId,
        env: EnvironmentTag,
        class: ActionClass,
        mut spec: RequestSpec,
        secret_refs: &[String],
    ) -> Result<HttpResponse, GatewayError> {
        let req = ActionRequest {
            agent,
            agent_instance: None,
            run_id,
            context_id: None,
            surface: None,
            env,
            class,
            tool: "fetch_url".into(),
            target: spec.url.clone(),
            params: json!({
                "method": spec.method,
                "url": spec.url,
                "headers": spec.headers,
            }),
            secret_refs: secret_refs.to_vec(),
            attestation: None,
        };
        let decision = self.gateway.authorize(&req).await?;
        if !decision.allow {
            return Err(GatewayError::Denied(
                decision.reason.unwrap_or_else(|| "http request denied".into()),
            ));
        }

        // Vault placeholders may sit in headers or in a text body (a login form posts
        // `{{vault:persona.customer/password}}`); both are resolved host-bound here and never
        // reach the agent.
        let body_text = spec
            .body
            .as_ref()
            .and_then(|b| std::str::from_utf8(b).ok())
            .map(str::to_string);
        let body_has_ref = body_text
            .as_deref()
            .is_some_and(|t| t.contains("{{vault:") || t.contains("$secret:"));
        if !spec.headers.is_empty() || !secret_refs.is_empty() || body_has_ref {
            let injected = self
                .gateway
                .inject_secrets_for_target(
                    &json!({
                        "headers": spec.headers,
                        // A JSON body is substituted inside its parsed value so a secret with
                        // quotes or backslashes stays correctly escaped.
                        "body": body_text.as_deref().map(|t| {
                            serde_json::from_str::<Value>(t)
                                .map(|v| json!({ "json": v }))
                                .unwrap_or_else(|_| json!({ "text": t }))
                        }),
                    }),
                    secret_refs,
                    Some(&spec.url),
                )
                .await?;
            if let Some(map) = injected
                .get("headers")
                .and_then(|v| serde_json::from_value::<BTreeMap<String, String>>(v.clone()).ok())
            {
                spec.headers = map;
            }
            if body_has_ref {
                let body = injected.get("body");
                if let Some(v) = body.and_then(|b| b.get("json")) {
                    spec.body = Some(serde_json::to_vec(v).unwrap_or_default());
                } else if let Some(t) = body.and_then(|b| b.get("text")).and_then(|v| v.as_str()) {
                    spec.body = Some(t.as_bytes().to_vec());
                }
            }
        }

        let resp = self
            .harness
            .send(spec)
            .await
            .map_err(|e| GatewayError::Driver(e.to_string()))?;
        Ok(resp)
    }

    pub async fn redact_response(&self, body: &Value, secret_refs: &[String]) -> Value {
        self.gateway.redact(body, secret_refs).await
    }
}

/// Shared page helpers: visibility, labels, Flutter accessibility, terms walls, tags.
/// Consent walls ("Before you start … Agree & Continue") put a checkbox next to
/// their Agree button; the scripts only find and tag controls, and the engine clicks the
/// tags with real input, because Flutter ignores clicks dispatched from scripts.
macro_rules! page_lib_js {
    () => {
        "const __vis = e => !!(e.offsetWidth || e.offsetHeight || e.getClientRects().length); \
  const __label = e => [e.getAttribute('aria-label'), e.textContent, e.value].filter(Boolean).join(' ').replace(/\\s+/g, ' ').trim(); \
  const __sleep = ms => new Promise(r => setTimeout(r, ms)); \
  const __semantics = () => { const ph = document.querySelector('flt-semantics-placeholder'); if (ph) ph.click(); return !!document.querySelector('flt-glass-pane, flutter-view'); }; \
  const __tag = (kind, name, el) => { document.querySelectorAll('[data-t3pt-' + kind + '=\"' + name + '\"]').forEach(e => e.removeAttribute('data-t3pt-' + kind)); el.setAttribute('data-t3pt-' + kind, name); }; \
  const __AGREE = /agree\\s*(&|and)\\s*continue|^(i\\s+)?agree$|^accept\\s*(&|and)\\s*continue$|^accept all( cookies)?$|^accept cookies$/i; \
  const __agreeAny = () => [...document.querySelectorAll('button, input[type=submit], input[type=button], [role=button]')].find(b => __vis(b) && __AGREE.test(__label(b))); \
  const __enabled = b => b && !b.disabled && b.getAttribute('aria-disabled') !== 'true'; \
  const __checked = c => c.checked || c.getAttribute('aria-checked') === 'true'; \
  const __settled = (t0, settleMs, flutter) => { if (Date.now() - t0 < settleMs) return false; const h = document.querySelector('flt-semantics-host'); \
    return flutter ? !!h && h.querySelectorAll('flt-semantics').length >= 3 : document.readyState === 'complete'; }; \
  async function findWall(maxMs, settleMs) { const t0 = Date.now(); let flutter = false; \
    while (true) { flutter = __semantics() || flutter; const agree = __agreeAny(); \
      if (agree) { let box = agree; for (let k = 0; k < 8 && box.parentElement; k++) { box = box.parentElement; if (box.querySelector('input[type=checkbox], [role=checkbox]')) break; } \
        const boxes = [...box.querySelectorAll('input[type=checkbox], [role=checkbox]')].filter(c => __vis(c) && !__checked(c)); \
        boxes.forEach((c, i) => __tag('wall', 'box-' + i, c)); __tag('wall', 'agree', agree); \
        let wall = agree; for (let k = 0; k < 8 && wall.parentElement && __label(wall).length < 60; k++) wall = wall.parentElement; \
        return { wall: __label(wall).slice(0, 160), boxes: boxes.length, flutter }; } \
      if (__settled(t0, settleMs, flutter) || Date.now() - t0 > maxMs) return { wall: null, flutter }; \
      await __sleep(300); } } "
    };
}

/// After a navigation: wait for the page to settle (Flutter boots after load, up to 8 s)
/// and tag the first terms wall, if any.
const WALLS_AFTER_NAV_JS: &str = concat!("(async () => { ", page_lib_js!(), "return JSON.stringify(await findWall(8000, 1000)); })()");

/// After a click: a wall the click opened animates in; one short look.
const WALLS_AFTER_CLICK_JS: &str = concat!("(async () => { ", page_lib_js!(), "await __sleep(400); return JSON.stringify(await findWall(1500, 0)); })()");

/// Waits (up to 2 s) for the wall's Agree button to enable once its box is ticked, and
/// re-tags it (Flutter may have rebuilt the node).
const WALL_AGREE_READY_JS: &str = concat!("(async () => { ", page_lib_js!(),
    "for (let i = 0; i < 10; i++) { const b = __agreeAny(); if (!b) return JSON.stringify({ ready: false, gone: true }); \
       if (__enabled(b)) { __tag('wall', 'agree', b); return JSON.stringify({ ready: true }); } await __sleep(200); } \
     const b = __agreeAny(); if (b) __tag('wall', 'agree', b); return JSON.stringify({ ready: false }); })()");

/// Whether the wall went away after Agree (waits up to 2.5 s for it to close).
const WALL_GONE_JS: &str = concat!("(async () => { ", page_lib_js!(),
    "for (let i = 0; i < 10; i++) { if (!__agreeAny()) return JSON.stringify({ gone: true }); await __sleep(250); } \
     return JSON.stringify({ gone: false }); })()");

/// A reference the driver clicks with real input: an element a page script tagged.
fn tag(kind: &str, name: &str) -> String {
    format!("css=[data-t3pt-{kind}=\"{name}\"]")
}

fn ok_word(ok: bool) -> &'static str {
    if ok {
        "ok"
    } else {
        "failed"
    }
}

/// Accepts terms/consent walls with real clicks (up to three passes: stacked walls, or a
/// retry of one that did not close): `find`
/// tags a wall's checkboxes and Agree button, the driver clicks them, and the wall must
/// be gone afterwards. Returns `{walls, blocking, flutter}`.
async fn accept_walls(drv: &mut BoxedDriver, find: &str) -> Value {
    let (mut walls, mut blocking, mut flutter) = (Vec::new(), false, false);
    let mut script = find;
    for _ in 0..3 {
        let found = page_json(&eval_note(drv, script).await);
        flutter |= found["flutter"].as_bool().unwrap_or(false);
        let Some(wall) = found["wall"].as_str() else {
            break;
        };
        if !walls.iter().any(|w| w == wall) {
            walls.push(wall.to_string());
        }
        for i in 0..found["boxes"].as_u64().unwrap_or(0) {
            let _ = drv.act(DriverAction::Click { reference: tag("wall", &format!("box-{i}")) }).await;
        }
        let ready = page_json(&eval_note(drv, WALL_AGREE_READY_JS).await);
        if !ready["gone"].as_bool().unwrap_or(false) {
            let _ = drv.act(DriverAction::Click { reference: tag("wall", "agree") }).await;
        }
        // A wall still animating in can ignore the first try; the next pass retries it.
        blocking = !page_json(&eval_note(drv, WALL_GONE_JS).await)["gone"].as_bool().unwrap_or(false);
        script = WALLS_AFTER_CLICK_JS;
    }
    json!({ "walls": walls, "blocking": blocking, "flutter": flutter })
}

/// Which wall check follows an action, if any.
fn wall_check_for(action: &DriverAction) -> Option<&'static str> {
    match action {
        DriverAction::Navigate { .. } | DriverAction::Back | DriverAction::Forward | DriverAction::Reload => {
            Some(WALLS_AFTER_NAV_JS)
        }
        DriverAction::Click { .. } | DriverAction::ClickText { .. } | DriverAction::Tap { .. } => {
            Some(WALLS_AFTER_CLICK_JS)
        }
        _ => None,
    }
}

/// What the agent is told about walls the engine met; None when there were none.
fn wall_note(v: &Value) -> Option<String> {
    let walls: Vec<&str> = v["walls"].as_array()?.iter().filter_map(Value::as_str).collect();
    let blocking = v["blocking"].as_bool().unwrap_or(false);
    if walls.is_empty() {
        return None;
    }
    Some(if blocking {
        format!(
            "a terms/consent wall is still covering the page after the engine ticked its checkbox and pressed Agree: {}. Nothing behind it can be used; record it if it cannot be accepted",
            walls.join(" | ")
        )
    } else {
        format!(
            "the engine accepted a terms/consent wall that covered the page (checkbox ticked, Agree pressed): {}",
            walls.join(" | ")
        )
    })
}

/// Further `LOGIN_PREPARE_JS` waits (~12 s each) given to an opened login page that shows
/// no form yet, before it is reported as having none.
const LOGIN_PAGE_EXTRA_WAITS: u32 = 4;

/// Waits (up to ~12 s) for a visible password field. When none shows after a moment and a
/// sign-in entry button is on the page, tags it and returns `entry: true` for the engine
/// to press.
const LOGIN_PREPARE_JS: &str = concat!("(async () => { ", page_lib_js!(),
    "const pw = () => [...document.querySelectorAll('input')].some(e => __vis(e) && (e.type || '').toLowerCase() === 'password'); \
  const t0 = Date.now(); \
  while (Date.now() - t0 < 12000) { __semantics(); \
    if (pw()) return JSON.stringify({ password_field: true }); \
    if (Date.now() - t0 > 1600) { \
      const b = [...document.querySelectorAll('button, a, [role=button], [role=link]')].find(b => __vis(b) && /^(sign\\s*in|log\\s*in|login|pinda|ngena)$/i.test(__label(b))); \
      if (b) { __tag('login', 'entry', b); return JSON.stringify({ password_field: false, entry: true }); } } \
    await __sleep(400); } \
  return JSON.stringify({ password_field: pw() }); })()");

/// Page state after submitting: waits (up to ~12 s) for the form to go away, returning
/// early once the page shows a message, so a refusal is reported with its text.
const LOGIN_SETTLE_JS: &str = "(async () => { const vis = e => !!(e.offsetWidth || e.offsetHeight || e.getClientRects().length); \
  const state = () => ({ url: location.href, \
    password_field: [...document.querySelectorAll('input')].some(e => vis(e) && (e.type || '').toLowerCase() === 'password'), \
    message: [...document.querySelectorAll('[role=alert], .error, .alert, [aria-live]')].map(e => e.textContent.trim()).filter(Boolean).join(' | ').slice(0, 200) }); \
  for (let i = 0; i < 30; i++) { await new Promise(r => setTimeout(r, 400)); const s = state(); \
    if (!s.password_field || (s.message && i >= 4)) return JSON.stringify(s); } \
  return JSON.stringify(state()); })()";

/// Signs the browser out: drops the origin's stored session (storage, script-visible
/// cookies, IndexedDB). HttpOnly cookies are out of a page script's reach.
const SIGN_OUT_JS: &str = "(async () => { try { localStorage.clear(); sessionStorage.clear(); } catch (e) {} \
  document.cookie.split(';').map(c => c.split('=')[0].trim()).filter(Boolean).forEach(n => { \
    for (const p of ['/', location.pathname]) document.cookie = n + '=; expires=Thu, 01 Jan 1970 00:00:00 GMT; path=' + p; }); \
  try { for (const d of (indexedDB.databases ? await indexedDB.databases() : [])) if (d.name) indexedDB.deleteDatabase(d.name); } catch (e) {} \
  return 'signed out'; })()";

/// Page state around a login: where we are and whether a password field is showing.
const LOGIN_STATE_JS: &str = "(() => { const vis = e => !!(e.offsetWidth || e.offsetHeight || e.getClientRects().length); \
  const pw = [...document.querySelectorAll('input')].some(e => vis(e) && (e.type || '').toLowerCase() === 'password'); \
  const err = [...document.querySelectorAll('[role=alert], .error, .alert, [aria-live]')].map(e => e.textContent.trim()).filter(Boolean).join(' | ').slice(0, 200); \
  return JSON.stringify({ url: location.href, password_field: pw, message: err }); })()";

/// Tags the password input, or the field before it (the username), for the engine to
/// click and type into. Snapshots from the session bridge carry no input type or name,
/// so the form is found in the page.
fn login_focus_js(field: &str) -> String {
    format!(
        "(() => {{ const which = '{field}'; const vis = e => !!(e.offsetWidth || e.offsetHeight || e.getClientRects().length); \
  const skip = ['hidden','checkbox','radio','submit','button','file','range','color']; \
  const inputs = [...document.querySelectorAll('input, textarea')].filter(e => vis(e) && !e.disabled && !skip.includes((e.type || '').toLowerCase())); \
  const pass = inputs.find(e => (e.type || '').toLowerCase() === 'password'); \
  if (!pass) return 'no password field'; \
  let el = pass; \
  if (which === 'user') {{ const before = inputs.filter(e => e !== pass && (e.compareDocumentPosition(pass) & Node.DOCUMENT_POSITION_FOLLOWING)); \
    const hint = e => [e.type, e.name, e.id, e.autocomplete, e.placeholder, e.getAttribute('aria-label')].join(' '); \
    el = before.find(e => /email|user|login|phone/i.test(hint(e))) || before[before.length - 1]; \
    if (!el) return 'no username field'; }} \
  document.querySelectorAll('[data-t3pt-login=\"' + which + '\"]').forEach(e => e.removeAttribute('data-t3pt-login')); \
  el.setAttribute('data-t3pt-login', which); el.focus(); \
  if (el.value) {{ const set = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(el), 'value'); if (set && set.set) set.set.call(el, ''); else el.value = ''; el.dispatchEvent(new Event('input', {{ bubbles: true }})); }} \
  return 'tagged'; }})()"
    )
}

/// Tags the unticked terms boxes of the sign-in page for the engine to click. Only boxes
/// that ask for acceptance: never "remember me" or a marketing opt-in.
const LOGIN_TERMS_JS: &str = concat!("(() => { ", page_lib_js!(),
    "__semantics(); \
  const text = c => [__label(c), c.id && (document.querySelector('label[for=\"' + CSS.escape(c.id) + '\"]') || {}).textContent, (c.closest('label') || {}).textContent].filter(Boolean).join(' '); \
  const boxes = [...document.querySelectorAll('input[type=checkbox], [role=checkbox]')].filter(c => __vis(c) && !__checked(c) \
    && /terms|privacy|i\\s+accept|i\\s+agree|i\\s+have\\s+read/i.test(text(c)) && !/marketing|newsletter|offers|promotion|remember/i.test(text(c))); \
  boxes.forEach((c, i) => __tag('login', 'terms-' + i, c)); \
  return JSON.stringify({ boxes: boxes.length }); })()");

/// Tags the sign-in button of the form holding the password field for the engine to
/// click; a form without one is submitted with requestSubmit.
const LOGIN_SUBMIT_JS: &str = "(() => { const pass = [...document.querySelectorAll('input')].find(e => (e.type || '').toLowerCase() === 'password'); \
  const form = pass && pass.form; const scope = form || document; \
  const label = b => [b.textContent, b.value, b.getAttribute('aria-label')].join(' '); \
  const btns = [...scope.querySelectorAll('button, input[type=submit], [role=button]')].filter(b => !b.disabled && b.getAttribute('aria-disabled') !== 'true'); \
  const b = btns.find(b => /sign\\s*in|log\\s*in|login|continue|submit|pinda/i.test(label(b)) && !/google|facebook|apple|microsoft|github|sign\\s*up|register|forgot|agree/i.test(label(b))) \
    || (form && btns.find(b => (b.type || '').toLowerCase() === 'submit')); \
  if (b) { document.querySelectorAll('[data-t3pt-login=\"submit\"]').forEach(e => e.removeAttribute('data-t3pt-login')); b.setAttribute('data-t3pt-login', 'submit'); return 'tagged'; } \
  if (form && form.requestSubmit) { form.requestSubmit(); return 'requestSubmit'; } \
  return 'no submit control'; })()";

/// A page script's JSON result; a driver may hand it back quoted once more.
fn page_json(s: &str) -> Value {
    match serde_json::from_str::<Value>(s) {
        Ok(Value::String(inner)) => serde_json::from_str(&inner).unwrap_or(Value::Null),
        Ok(v) => v,
        Err(_) => Value::Null,
    }
}

async fn eval_note(drv: &mut BoxedDriver, script: &str) -> String {
    match drv.act(DriverAction::Evaluate { script: script.to_string() }).await {
        Ok(r) => r.notes.first().cloned().unwrap_or_default(),
        Err(e) => format!("error: {e}"),
    }
}

/// The honest result of a vault login: it succeeded only if the page left the
/// sign-in form. Never carries a credential.
fn login_outcome(entry: &str, before: &str, after: &str, steps: &[String], submit: &str) -> Value {
    let b = page_json(before);
    let a = page_json(after);
    let still_on_form = a.get("password_field").and_then(|v| v.as_bool()).unwrap_or(true);
    let had_form = b.get("password_field").and_then(|v| v.as_bool()).unwrap_or(false);
    let ok = had_form && !still_on_form;
    let reason = if !had_form {
        "no sign-in form on this page: navigate to the login page (and accept any consent wall) first"
    } else if still_on_form {
        "still on the sign-in form after submitting: the credentials were refused, a consent wall or captcha blocked it, or the form needs another step"
    } else {
        "left the sign-in form"
    };
    json!({
        "ok": ok,
        "entry": entry,
        "mode": "engine_form_fill",
        "url_before": b.get("url"),
        "url_after": a.get("url"),
        "page_message": a.get("message"),
        "steps": steps,
        "submit": submit,
        "reason": reason,
    })
}

#[cfg(test)]
mod vault_login_outcome_tests {
    use super::*;

    #[test]
    fn a_login_counts_only_when_the_page_leaves_the_sign_in_form() {
        let before = r#"{"url":"https://t.example/login","password_field":true,"message":""}"#;
        let stuck = r#"{"url":"https://t.example/login","password_field":true,"message":"Invalid credentials"}"#;
        let home = r#"{"url":"https://t.example/dashboard","password_field":false,"message":""}"#;
        let steps = vec!["user: typed".to_string(), "password: typed".to_string()];
        let v = login_outcome("persona.admin", before, stuck, &steps, "clicked");
        assert_eq!(v["ok"], false);
        assert_eq!(v["page_message"], "Invalid credentials");
        assert!(v["reason"].as_str().unwrap().contains("still on the sign-in form"));
        let v = login_outcome("persona.admin", before, home, &steps, "clicked");
        assert_eq!(v["ok"], true);
        assert_eq!(v["url_after"], "https://t.example/dashboard");
        // No form to start with is a failure that tells the agent what to do.
        let v = login_outcome("persona.admin", home, home, &steps, "no submit control");
        assert_eq!(v["ok"], false);
        assert!(v["reason"].as_str().unwrap().contains("navigate to the login page"));
        // Evaluate results can arrive JSON-quoted.
        let quoted = serde_json::to_string(before).unwrap();
        let v = login_outcome("persona.admin", &quoted, home, &steps, "clicked");
        assert_eq!(v["ok"], true);
    }

    #[test]
    fn the_outcome_never_carries_a_credential() {
        let steps = vec!["user: typed".to_string()];
        let v = login_outcome("persona.admin", "{}", "{}", &steps, "clicked");
        let text = v.to_string();
        assert!(!text.contains("password\":\""), "{text}");
    }

    #[test]
    fn the_focus_script_names_its_field() {
        assert!(login_focus_js("user").contains("const which = 'user'"));
        assert!(login_focus_js("password").contains("const which = 'password'"));
    }
}

#[cfg(test)]
mod ensure_persona_tests {
    use super::*;
    use crate::policy::{CompiledPolicy, GatewayPolicy};
    use crate::secrets::{BrokerError, SecretBroker, SecretHandle};
    use std::sync::Mutex as StdMutex;
    use t3rnel_power_testing_core::{ProjectId, SurfaceKind};
    use t3rnel_power_testing_drivers::{DriverError, SurfaceDriver};
    use zeroize::Zeroizing;

    const BASE: &str = "http://127.0.0.1:9/app/";

    struct Vault;
    #[async_trait::async_trait]
    impl SecretBroker for Vault {
        async fn resolve(&self, h: &SecretHandle) -> Result<Zeroizing<String>, BrokerError> {
            Ok(Zeroizing::new(
                json!({ "email": format!("{}@t.example", h.name), "password": "pw-not-echoed",
                        "host": "127.0.0.1", "login_url": "http://127.0.0.1:9/app/#/login" })
                .to_string(),
            ))
        }
        async fn list_names(&self) -> Result<Vec<String>, BrokerError> {
            Ok(vec![])
        }
        async fn health(&self) -> Result<(), BrokerError> {
            Ok(())
        }
    }

    /// A page that starts on onboarding (no form until the login_url is opened), then
    /// leaves the form once credentials are submitted.
    #[derive(Clone, Default)]
    struct FakePage {
        log: Arc<StdMutex<Vec<String>>>,
        on_form: Arc<StdMutex<bool>>,
        /// A terms wall covering the page; `sticky` = Agree does not close it.
        wall: Arc<StdMutex<bool>>,
        sticky: bool,
        /// The sign-in form refuses to submit until its own terms box is ticked.
        needs_terms: bool,
        terms_ticked: Arc<StdMutex<bool>>,
        /// Waits on the login page that pass before its form shows (a slow connection).
        slow_waits: Arc<StdMutex<u32>>,
    }
    #[async_trait::async_trait]
    impl SurfaceDriver for FakePage {
        fn name(&self) -> &'static str {
            "fake"
        }
        async fn capabilities(&self) -> Capabilities {
            Capabilities { can_evaluate: true, ..Default::default() }
        }
        async fn open(&mut self, _: SessionSpec) -> Result<(), DriverError> {
            Ok(())
        }
        async fn snapshot(&mut self) -> Result<Snapshot, DriverError> {
            Err(DriverError::Tool("unused".into()))
        }
        async fn act(&mut self, a: DriverAction) -> Result<ActResult, DriverError> {
            let mut form = self.on_form.lock().unwrap();
            let note = match &a {
                DriverAction::Navigate { url } => {
                    self.log.lock().unwrap().push(format!("nav {url}"));
                    *form = url.ends_with("#/login");
                    String::new()
                }
                DriverAction::Type { text, .. } => {
                    self.log.lock().unwrap().push(format!("type {text}"));
                    String::new()
                }
                DriverAction::Evaluate { script } if script == SIGN_OUT_JS => {
                    self.log.lock().unwrap().push("sign out".into());
                    "signed out".into()
                }
                DriverAction::Click { reference } => {
                    self.log.lock().unwrap().push(format!("click {reference}"));
                    if reference == &tag("login", "terms-0") {
                        *self.terms_ticked.lock().unwrap() = true;
                    }
                    if reference == &tag("login", "submit") && (!self.needs_terms || *self.terms_ticked.lock().unwrap()) {
                        *form = false;
                    }
                    if reference == &tag("wall", "agree") && !self.sticky {
                        *self.wall.lock().unwrap() = false;
                    }
                    String::new()
                }
                DriverAction::Evaluate { script }
                    if script == LOGIN_PREPARE_JS && *form && *self.slow_waits.lock().unwrap() > 0 =>
                {
                    *self.slow_waits.lock().unwrap() -= 1;
                    json!({ "password_field": false }).to_string()
                }
                DriverAction::Evaluate { script } if script == LOGIN_SUBMIT_JS => "tagged".into(),
                DriverAction::Evaluate { script } if script.contains("'terms-'") && self.needs_terms => {
                    json!({ "boxes": 1 }).to_string()
                }
                DriverAction::Evaluate { script } if script.contains("const which") => "tagged".into(),
                DriverAction::Evaluate { script } if script.contains("findWall(") && *self.wall.lock().unwrap() => {
                    json!({ "wall": "BEFORE YOU START Agree & Continue", "boxes": 1, "flutter": true }).to_string()
                }
                DriverAction::Evaluate { script } if script == WALL_AGREE_READY_JS => json!({ "ready": true }).to_string(),
                DriverAction::Evaluate { script } if script == WALL_GONE_JS => {
                    json!({ "gone": !*self.wall.lock().unwrap() }).to_string()
                }
                DriverAction::Evaluate { .. } => {
                    let url = if *form { "http://127.0.0.1:9/app/#/login" } else { "http://127.0.0.1:9/app/#/home" };
                    // Quoted once more, as the session bridge returns it.
                    json!(json!({ "url": url, "password_field": *form, "message": "" }).to_string()).to_string()
                }
                _ => String::new(),
            };
            Ok(ActResult { ok: true, error: None, snapshot: None, screenshot_png: None, notes: vec![note] })
        }
        async fn close(&mut self) -> Result<(), DriverError> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn the_engine_signs_in_switches_and_signs_out_per_task_persona() {
        let policy = GatewayPolicy::baseline(vec!["http://127.0.0.1:9/*".into()], vec![]);
        let gw = Arc::new(Gateway::new(CompiledPolicy::compile(policy), Arc::new(Vault)));
        let surface = Surface {
            id: SurfaceId::new(),
            project_id: ProjectId::new(),
            kind: SurfaceKind::WebConsumer,
            name: "app".into(),
            base: Some(BASE.into()),
            package: None,
            driver: None,
            proxy_of: None,
            proxy: false,
            env: EnvironmentTag::Local,
            created_at: chrono::Utc::now(),
        };
        let page = FakePage::default();
        let log = page.log.clone();
        let spec = SessionSpec { start_url: Some(BASE.into()), ..Default::default() };
        let h = GatewayDriverHandle::open(gw, &surface, RunId::new(), AgentRole::Cartographer, Box::new(page), spec)
            .await
            .expect("open");

        // Anonymous on a fresh browser: nothing to do.
        assert!(h.ensure_persona(AgentRole::Cartographer, None).await.is_none());

        // Sign in: no form on onboarding, so the vault entry's login_url is opened.
        let r = h.ensure_persona(AgentRole::Cartographer, Some("persona.customer")).await.unwrap();
        assert_eq!(r["sign_in"]["ok"], true, "{r}");
        assert_eq!(r["sign_in"]["url_after"], "http://127.0.0.1:9/app/#/home");
        assert!(!r.to_string().contains("pw-not-echoed"), "the result never carries the password");
        assert!(log.lock().unwrap().contains(&"nav http://127.0.0.1:9/app/#/login".to_string()));
        assert!(log.lock().unwrap().contains(&"type pw-not-echoed".to_string()));

        // Same persona again: already signed in.
        assert!(h.ensure_persona(AgentRole::Cartographer, Some("persona.customer")).await.is_none());

        // Another persona: sign out first, then sign in.
        let r = h.ensure_persona(AgentRole::Cartographer, Some("persona.provider")).await.unwrap();
        assert_eq!(r["signed_out_of"], "persona.customer");
        assert_eq!(r["sign_in"]["ok"], true, "{r}");

        // Anonymous: sign out only.
        let r = h.ensure_persona(AgentRole::Cartographer, None).await.unwrap();
        assert_eq!(r["signed_out_of"], "persona.provider");
        assert!(r.get("sign_in").is_none());
        assert_eq!(log.lock().unwrap().iter().filter(|l| *l == "sign out").count(), 2);
    }

    #[test]
    fn page_results_parse_whether_or_not_the_driver_quoted_them_again() {
        assert_eq!(page_json(r#"{"password_field":true}"#)["password_field"], true);
        assert_eq!(page_json(r#""{\"password_field\":true}""#)["password_field"], true);
        assert_eq!(page_json("error: boom"), Value::Null);
    }

    async fn open_handle(page: FakePage) -> GatewayDriverHandle {
        let policy = GatewayPolicy::baseline(vec!["http://127.0.0.1:9/*".into()], vec![]);
        let gw = Arc::new(Gateway::new(CompiledPolicy::compile(policy), Arc::new(Vault)));
        let surface = Surface {
            id: SurfaceId::new(),
            project_id: ProjectId::new(),
            kind: SurfaceKind::WebConsumer,
            name: "app".into(),
            base: Some(BASE.into()),
            package: None,
            driver: None,
            proxy_of: None,
            proxy: false,
            env: EnvironmentTag::Local,
            created_at: chrono::Utc::now(),
        };
        let spec = SessionSpec { start_url: Some(BASE.into()), ..Default::default() };
        GatewayDriverHandle::open(gw, &surface, RunId::new(), AgentRole::Actor, Box::new(page), spec)
            .await
            .expect("open")
    }

    #[tokio::test]
    async fn a_terms_wall_after_navigation_is_accepted_with_real_clicks_and_reported() {
        let page = FakePage::default();
        *page.wall.lock().unwrap() = true;
        let log = page.log.clone();
        let h = open_handle(page).await;
        let res = h.act(AgentRole::Actor, DriverAction::Navigate { url: BASE.into() }).await.unwrap();
        let note = res.notes.iter().find(|n| n.contains("terms/consent wall")).expect("wall reported");
        assert!(note.contains("accepted") && note.contains("BEFORE YOU START"), "{note}");
        {
            let log = log.lock().unwrap();
            let box_at = log.iter().position(|l| *l == format!("click {}", tag("wall", "box-0"))).expect("box ticked");
            let agree_at = log.iter().position(|l| *l == format!("click {}", tag("wall", "agree"))).expect("agree pressed");
            assert!(box_at < agree_at, "the checkbox is ticked before Agree: {log:?}");
        }
        // No wall: a plain navigation adds no note.
        let res = h.act(AgentRole::Actor, DriverAction::Navigate { url: BASE.into() }).await.unwrap();
        assert!(!res.notes.iter().any(|n| n.contains("terms/consent wall")));
    }

    #[tokio::test]
    async fn a_wall_that_will_not_close_is_reported_as_blocking() {
        let page = FakePage { sticky: true, ..Default::default() };
        *page.wall.lock().unwrap() = true;
        let h = open_handle(page).await;
        let res = h.act(AgentRole::Actor, DriverAction::Navigate { url: BASE.into() }).await.unwrap();
        assert!(res.notes.iter().any(|n| n.contains("still covering the page")), "{:?}", res.notes);
    }

    /// Some sign-in forms keep their own "I accept the Terms" box: unticked, the form
    /// refuses to send anything, which was reported as a sign-in defect of the site.
    #[tokio::test]
    async fn sign_in_ticks_the_login_forms_own_terms_box_before_submitting() {
        let page = FakePage { needs_terms: true, ..Default::default() };
        let log = page.log.clone();
        let h = open_handle(page).await;
        let r = h.ensure_persona(AgentRole::Actor, Some("persona.provider")).await.unwrap();
        assert_eq!(r["sign_in"]["ok"], true, "{r}");
        let log = log.lock().unwrap();
        let tick = log.iter().position(|l| *l == format!("click {}", tag("login", "terms-0"))).expect("terms ticked");
        let submit = log.iter().position(|l| *l == format!("click {}", tag("login", "submit"))).expect("submitted");
        assert!(tick < submit, "the box is ticked before submitting: {log:?}");
    }

    /// A large app on a slow connection was reported as having no sign-in form.
    #[tokio::test]
    async fn sign_in_waits_for_a_login_page_that_is_slow_to_show_its_form() {
        let page = FakePage { slow_waits: Arc::new(StdMutex::new(3)), ..Default::default() };
        let left = page.slow_waits.clone();
        let log = page.log.clone();
        let h = open_handle(page).await;
        let r = h.ensure_persona(AgentRole::Actor, Some("persona.customer")).await.unwrap();
        assert_eq!(r["sign_in"]["ok"], true, "{r}");
        assert_eq!(r["sign_in"]["steps"][1], "sign-in form showing", "{r}");
        assert_eq!(*left.lock().unwrap(), 0);
        assert_eq!(log.lock().unwrap().iter().filter(|l| l.starts_with("nav ") && l.ends_with("#/login")).count(), 1);
    }

    #[test]
    fn walls_are_checked_after_navigation_and_clicks_only() {
        assert_eq!(wall_check_for(&DriverAction::Navigate { url: BASE.into() }), Some(WALLS_AFTER_NAV_JS));
        assert_eq!(wall_check_for(&DriverAction::Click { reference: "@e1".into() }), Some(WALLS_AFTER_CLICK_JS));
        assert_eq!(wall_check_for(&DriverAction::Screenshot), None);
        assert!(wall_note(&json!({ "walls": [], "blocking": false })).is_none());
    }
}
