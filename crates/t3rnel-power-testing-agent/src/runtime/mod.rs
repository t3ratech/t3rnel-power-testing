//! Tool executor mapping agent calls onto gateway-mediated drivers, HTTP client,
//! artefact store, worktree-confined test emitter, and database repository.

mod approval;
mod args;
#[cfg(test)]
mod default_driver_tests;
mod evidence;
#[cfg(test)]
mod lost_browser_tests;
mod page;
mod tools_browser;
mod tools_code;
mod tools_state;

use async_trait::async_trait;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use t3rnel_power_testing_bus::Bus;
use t3rnel_power_testing_core::*;
use t3rnel_power_testing_gateway::{
    ActionRequest, ApprovalBroker, CompiledPolicy, DriverAction, Gateway, GatewayDriverHandle, GatewayHttpClient, GatewayPolicy,
    LockedSecretBroker, SecretBroker, Snapshot, StoreVaultBroker,
};
use t3rnel_power_testing_host::ports::OperatorInbox;
use t3rnel_power_testing_store::{self as store, Store};
use url::Url;

pub use approval::InboxApprovalBroker;
pub(crate) use args::*;
pub use page::{extract_headings_and_landmarks, synthesize_dom_artefact};

use crate::loop_::ToolExecutor;
use crate::tools::names;

#[derive(Clone)]
pub struct ExecutorDeps {
    pub store: Store,
    pub bus: Bus,
    pub run_id: RunId,
    pub task_id: Option<TaskId>,
    pub context_id: Option<ContextId>,
    pub cycle: u32,
    pub agent: AgentRole,
    pub drivers: Arc<tokio::sync::RwLock<HashMap<SurfaceId, Arc<GatewayDriverHandle>>>>,
    pub http: GatewayHttpClient,
    pub inbox: Arc<dyn OperatorInbox>,
    pub project_id: ProjectId,
    pub gateway: Option<Arc<Gateway>>,
    pub master_key: Option<VaultMasterKey>,
}

impl ExecutorDeps {
    pub fn build_project_gateway(
        store: Store,
        inbox: Arc<dyn OperatorInbox>,
        project_id: ProjectId,
        scope_allow: Vec<String>,
        scope_deny: Vec<String>,
        master_key: Option<VaultMasterKey>,
        attestations: Vec<SignedAttestation>,
    ) -> Arc<Gateway> {
        let secrets: Arc<dyn SecretBroker> = match master_key {
            Some(ref mk) => Arc::new(StoreVaultBroker::new(store, mk.clone())),
            None => Arc::new(LockedSecretBroker),
        };
        let approvals: Arc<dyn ApprovalBroker> = Arc::new(InboxApprovalBroker {
            inbox,
            project_id,
        });
        let policy = CompiledPolicy::compile(GatewayPolicy::baseline(scope_allow, scope_deny));
        let mut gw = Gateway::new(policy, secrets)
            .with_approvals(approvals)
            .with_attestations(attestations);
        if let Some(mk) = master_key {
            gw = gw.with_master_key(mk);
        }
        Arc::new(gw)
    }

    pub async fn build_gateway_for_project(
        store: &Store,
        inbox: Arc<dyn OperatorInbox>,
        project_id: ProjectId,
        master_key: Option<VaultMasterKey>,
    ) -> Arc<Gateway> {
        let mut allow = Vec::new();
        let mut deny = Vec::new();

        if let Ok(Some(proj)) = store::projects::get(store, project_id).await {
            if let Ok(cfg) = serde_json::from_value::<store::projects::ProjectConfig>(proj.config) {
                allow.extend(cfg.scope_allow);
                deny.extend(cfg.scope_deny);
            }
        }

        if allow.is_empty() {
            if let Ok(surfaces) = store::misc::surfaces_for_project(store, project_id).await {
                for s in surfaces {
                    if let Some(base) = s.base {
                        if let Ok(u) = Url::parse(base.trim()) {
                            if let Some(host) = u.host_str() {
                                let port = u.port().map(|p| format!(":{}", p)).unwrap_or_default();
                                allow.push(format!("{}://{}{}", u.scheme(), host, port));
                            }
                        }
                    }
                }
            }
        }

        let attestations = match master_key.as_ref() {
            Some(mk) => Self::attestations_from_proofs(store, project_id, mk).await,
            None => Vec::new(),
        };
        Self::build_project_gateway(
            store.clone(),
            inbox,
            project_id,
            allow,
            deny,
            master_key,
            attestations,
        )
    }

    /// Mint one signed attestation per verified, unexpired ownership proof, scoped to the
    /// proven origin and expiring with it. Hostile actions are authorised by these.
    async fn attestations_from_proofs(
        store: &Store,
        project_id: ProjectId,
        mk: &VaultMasterKey,
    ) -> Vec<SignedAttestation> {
        let rows = match store::projects::active_scope_attestations(store, project_id).await {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!("loading scope attestations for {project_id}: {e}");
                return Vec::new();
            }
        };
        rows.into_iter()
            .filter(|r| matches!(r.method.as_str(), "well_known" | "dns_txt"))
            .filter_map(|r| {
                SignedAttestation::issue(
                    format!("att-proof-{}", r.id),
                    r.target.clone(),
                    r.issued_by.clone(),
                    r.expires_at,
                    mk.as_bytes(),
                )
                .map_err(|e| tracing::warn!("minting attestation for {}: {e}", r.target))
                .ok()
            })
            .collect()
    }
}

pub struct RuntimeExecutor {
    pub(crate) deps: ExecutorDeps,
    pub(crate) gateway: Arc<Gateway>,
    pub(crate) default_surface: Option<SurfaceId>,
    /// Scenarios this task was given; `finish` is sent back while any has no verdict.
    pub(crate) assigned_claims: Vec<ClaimId>,
    /// The document this task reads, with the text of its passages by span id.
    pub(crate) document: Option<(DocumentId, HashMap<String, String>)>,
    pub(crate) claims_recorded: AtomicBool,
    /// Set by the first successful look at the system under test.
    pub(crate) observed: AtomicBool,
    /// Every call to the system under test, in order: `E1` is the first.
    pub(crate) evidence: Mutex<Vec<evidence::Evidence>>,
    /// The line of the call that just ran, until it is written into the task's record.
    last_evidence: Mutex<Option<String>>,
    /// The browsers and devices this agent has used.
    used_drivers: Mutex<HashMap<SurfaceId, Arc<GatewayDriverHandle>>>,
    pub(crate) unfinished_objections: AtomicU32,
}

/// How often `finish` is sent back for scenarios that still have no verdict.
const MAX_UNFINISHED_OBJECTIONS: u32 = 2;

/// What the agent is told when its own browser is gone.
pub(crate) const BROWSER_LOST: &str = "the connection to the tester's own browser is lost. That is \
     a fault of the tester, not of the system under test, so nothing was recorded. Do not report \
     it; the work stays open and is tested again later. Call `finish` now.";

/// Tools whose success means the agent saw the system under test.
pub(crate) fn looks_at_target(tool: &str) -> bool {
    matches!(
        tool,
        names::NAV
            | names::SNAPSHOT
            | names::OBSERVE
            | names::SCREENSHOT
            | names::EVALUATE
            | names::WAIT_FOR
            | names::FETCH_URL
    )
}

pub fn task_surface(payload: &Value) -> Option<SurfaceId> {
    payload
        .get("surface_id")
        .and_then(Value::as_str)
        .and_then(|s| SurfaceId::parse(s).ok())
}

pub(crate) fn default_driver(
    open: &[SurfaceId],
    task_surface: Option<SurfaceId>,
) -> Result<SurfaceId, String> {
    if let Some(s) = task_surface {
        if open.contains(&s) {
            return Ok(s);
        }
    }
    match open {
        [only] => Ok(*only),
        [] => Err("no browser is open for this surface; test it with `fetch_url`".into()),
        _ => Err(format!("{} drivers open; pass surface id", open.len())),
    }
}

impl RuntimeExecutor {
    pub fn new(deps: ExecutorDeps) -> Self {
        let gateway = deps.gateway.clone().unwrap_or_else(|| {
            ExecutorDeps::build_project_gateway(
                deps.store.clone(),
                deps.inbox.clone(),
                deps.project_id,
                vec![],
                vec![],
                deps.master_key.clone(),
                vec![],
            )
        });
        Self {
            deps,
            gateway,
            default_surface: None,
            assigned_claims: Vec::new(),
            document: None,
            claims_recorded: AtomicBool::new(false),
            observed: AtomicBool::new(false),
            evidence: Default::default(),
            last_evidence: Default::default(),
            used_drivers: Default::default(),
            unfinished_objections: AtomicU32::new(0),
        }
    }

    pub fn with_assigned_claims(mut self, claims: Vec<ClaimId>) -> Self {
        self.assigned_claims = claims;
        self
    }

    pub fn with_document(mut self, document: Option<(DocumentId, HashMap<String, String>)>) -> Self {
        self.document = document;
        self
    }

    /// Why `finish` must wait: assigned scenarios that still have no verdict, or a document part
    /// that gave no claim (asked once, because a part can have nothing to test).
    pub(crate) async fn unfinished_scenarios(&self) -> Option<String> {
        if let Some((_, passages)) = &self.document {
            let asked = self.unfinished_objections.load(Ordering::Relaxed) > 0;
            if asked || self.claims_recorded.load(Ordering::Relaxed) {
                return None;
            }
            self.unfinished_objections.fetch_add(1, Ordering::Relaxed);
            return Some(format!(
                "FINISH REJECTED: none of the {} passages has a claim. Record with `emit_claims` what \
                 they say the system does; if they say nothing testable, finish again with the reason.",
                passages.len()
            ));
        }
        if self.assigned_claims.is_empty()
            || self.browser_lost()
            || self.unfinished_objections.load(Ordering::Relaxed) >= MAX_UNFINISHED_OBJECTIONS
        {
            return None;
        }
        let mut open = Vec::new();
        for id in &self.assigned_claims {
            if let Ok(Some(c)) = store::claims::get(&self.deps.store, *id).await {
                if c.verdict == ClaimVerdict::NotYetTested {
                    open.push(format!("{id}: {}", c.text));
                }
            }
        }
        if open.is_empty() {
            return None;
        }
        self.unfinished_objections.fetch_add(1, Ordering::Relaxed);
        Some(format!(
            "FINISH REJECTED: {} scenario(s) still have no verdict. Test each and call \
             `emit_claim_verdict` (use untestable with the reason only if it truly cannot \
             be exercised):\n{}",
            open.len(),
            open.join("\n")
        ))
    }

    pub fn with_default_surface(mut self, surface: Option<SurfaceId>) -> Self {
        self.default_surface = surface;
        self
    }

    /// Whether a browser or device this agent used is gone. Nothing it reports then is about the
    /// system under test.
    pub(crate) fn browser_lost(&self) -> bool {
        self.used_drivers.lock().unwrap().values().any(|d| d.connection_lost())
    }

    pub(crate) async fn driver_for(
        &self,
        surface: Option<&str>,
    ) -> Result<(SurfaceId, Arc<GatewayDriverHandle>), String> {
        let (id, driver) = self.open_driver(surface).await?;
        self.used_drivers.lock().unwrap().insert(id, driver.clone());
        Ok((id, driver))
    }

    async fn open_driver(
        &self,
        surface: Option<&str>,
    ) -> Result<(SurfaceId, Arc<GatewayDriverHandle>), String> {
        let drivers = self.deps.drivers.read().await;
        if let Some(sid) = surface {
            let id = SurfaceId::parse(sid).map_err(|e| format!("bad surface id: {e}"))?;
            return drivers
                .get(&id)
                .map(|d| (id, d.clone()))
                .ok_or_else(|| format!("no open driver for surface {sid}"));
        }
        let open: Vec<SurfaceId> = drivers.keys().copied().collect();
        let id = default_driver(&open, self.default_surface)?;
        let d = drivers.get(&id).expect("id came from the map");
        Ok((id, d.clone()))
    }

    pub(crate) async fn act_simple(
        &self,
        args: &Value,
        action: DriverAction,
    ) -> Result<Value, String> {
        let surface = args.get("surface").and_then(|v| v.as_str());
        let (_, drv) = self.driver_for(surface).await?;
        let res = drv
            .act(self.deps.agent, action)
            .await
            .map_err(|e| e.to_string())?;
        serde_json::to_value(&res).map_err(|e| e.to_string())
    }

    pub(crate) fn emit(&self, kind: EventKind, payload: Value) {
        let bus = self.deps.bus.clone();
        let run = self.deps.run_id;
        let cycle = self.deps.cycle;
        let agent = self.deps.agent;
        tokio::spawn(async move {
            if let Err(e) = bus.emit(run, cycle, kind, agent, payload).await {
                tracing::warn!("agent runtime failed to emit event: {e}");
            }
        });
    }

    pub(crate) async fn resolve_surface_and_target(
        &self,
        args: &Value,
    ) -> Result<(Option<SurfaceId>, EnvironmentTag, String), String> {
        let raw_target = explicit_target(args);

        let sid_opt = args
            .get("surface")
            .and_then(|v| v.as_str())
            .and_then(|s| SurfaceId::parse(s).ok())
            .or(self.default_surface);

        if let Some(sid) = sid_opt {
            if let Ok(Some(surface)) = store::misc::get_surface(&self.deps.store, sid).await {
                let target = raw_target
                    .or(surface.base)
                    .unwrap_or_else(|| "internal".into());
                return Ok((Some(sid), surface.env, target));
            }
        }

        if let Some(target) = raw_target {
            if let Ok(surfaces) =
                store::misc::surfaces_for_project(&self.deps.store, self.deps.project_id).await
            {
                if let Some(matched) = surfaces.into_iter().find(|s| {
                    s.base
                        .as_deref()
                        .and_then(|b| Url::parse(b).ok())
                        .and_then(|bu| Url::parse(&target).ok().map(|tu| bu.host_str() == tu.host_str()))
                        .unwrap_or(false)
                }) {
                    return Ok((Some(matched.id), matched.env, target));
                }
            }
            return Ok((None, EnvironmentTag::Staging, target));
        }

        Ok((None, EnvironmentTag::Local, "internal".into()))
    }

    pub(crate) fn classify_tool(&self, tool: &str) -> ActionClass {
        if self.deps.agent == AgentRole::RedTeam
            && matches!(tool, names::FETCH_URL | names::EVALUATE)
        {
            return ActionClass::Hostile;
        }
        match tool {
            names::CLICK
            | names::FILL
            | names::TYPE
            | names::SELECT
            | names::PRESS
            | names::VAULT_LOGIN
            | names::EMIT_TEST_FILE => ActionClass::Write,
            _ => ActionClass::Read,
        }
    }

    async fn enforce_gateway(
        &self,
        tool: &str,
        args: &Value,
    ) -> Result<(Value, Option<String>), String> {
        let (surface_id, env, target) = self.resolve_surface_and_target(args).await?;
        let class = if tool == names::RUN_SCANNER {
            args.get("scanner")
                .and_then(|v| v.as_str())
                .and_then(t3rnel_power_testing_gateway::ScannerKind::parse)
                .map(|k| k.meta().action_class)
                .unwrap_or(ActionClass::Hostile)
        } else {
            self.classify_tool(tool)
        };
        let secret_refs: Vec<String> = args
            .get("entry")
            .and_then(|v| v.as_str())
            .map(|e| vec![e.to_string()])
            .unwrap_or_default();
        let attestation = args
            .get("attestation")
            .and_then(|v| serde_json::from_value::<SignedAttestation>(v.clone()).ok());

        let req = ActionRequest {
            agent: self.deps.agent,
            agent_instance: None,
            run_id: self.deps.run_id,
            context_id: self.deps.context_id,
            surface: surface_id,
            env,
            class,
            tool: tool.to_string(),
            target: target.clone(),
            params: args.clone(),
            secret_refs: secret_refs.clone(),
            attestation,
        };

        let decision = self
            .gateway
            .authorize(&req)
            .await
            .map_err(|e| format!("gateway error: {e}"))?;
        if !decision.allow {
            let reason = decision.reason.unwrap_or_else(|| "denied by gateway".into());
            let kind = if reason.contains("secret-like") {
                EventKind::SecretLeakDetected
            } else {
                EventKind::ScopeViolation
            };
            self.emit(
                kind,
                json!({
                    "tool": tool,
                    "target": target,
                    "reason": reason,
                    "agent": self.deps.agent.as_str(),
                }),
            );
            return Err(format!("gateway denied `{tool}`: {reason}"));
        }

        let target_hint = if target == "internal" {
            None
        } else {
            Some(target)
        };
        if !secret_refs.is_empty() && tool != names::VAULT_LOGIN {
            let injected = self
                .gateway
                .inject_secrets_for_target(args, &secret_refs, target_hint.as_deref())
                .await
                .map_err(|e| format!("secret injection failed: {e}"))?;
            return Ok((injected, target_hint));
        }
        Ok((args.clone(), target_hint))
    }

    /// Stores the page, its console and its failed requests as evidence.
    fn keep_page(&self, snap: &Snapshot) -> Vec<ArtefactRef> {
        let console = json!({ "errors": snap.console_errors, "count": snap.console_errors.len() });
        let network = json!({
            "url": snap.url,
            "failed_requests": snap.failed_requests,
            "failed_count": snap.failed_requests.len(),
        });
        [
            ("dom_compressed", "text/html", synthesize_dom_artefact(snap)),
            ("console", "application/json", console.to_string()),
            ("network_summary", "application/json", network.to_string()),
        ]
        .into_iter()
        .filter_map(|(role, mime, content)| {
            let mut kept = self.deps.store.artefacts().put(content.as_bytes(), mime).ok()?;
            kept.role = role.into();
            kept.label = Some(role.into());
            Some(kept)
        })
        .collect()
    }

    pub(crate) async fn record_observation(
        &self,
        surface: SurfaceId,
        snap: &Snapshot,
        persona: Option<&str>,
    ) -> Result<ObservationId, String> {
        let (headings, landmark_roles) = extract_headings_and_landmarks(snap);
        let fp = Observation::compute_fingerprint(&snap.url, &snap.title, &headings, &landmark_roles);
        if let Err(e) = store::observations::touch_state(
            &self.deps.store,
            surface,
            &fp,
            Some(&snap.url),
            if snap.title.is_empty() {
                None
            } else {
                Some(snap.title.as_str())
            },
            &headings,
            self.deps.run_id,
        )
        .await
        {
            tracing::warn!("failed to record surface state touch: {e}");
        }

        let artefacts = self.keep_page(snap);
        let obs = Observation {
            id: ObservationId::new(),
            run_id: self.deps.run_id,
            surface_id: surface,
            url: snap.url.clone(),
            state_fingerprint: fp,
            persona: persona.map(|s| s.to_string()),
            theme: None,
            locale: None,
            viewport: None,
            build: snap
                .build
                .clone()
                .and_then(|v| serde_json::from_value(v).ok())
                .unwrap_or_default(),
            artefacts,
            summary: ObservationSummary {
                title: if snap.title.is_empty() {
                    None
                } else {
                    Some(snap.title.clone())
                },
                headings,
                landmark_roles,
                interactive_count: snap.elements.iter().filter(|e| e.role.as_deref() != Some("heading")).count(),
                console_errors: snap.console_errors.len(),
                failed_requests: snap.failed_requests.len(),
                notes: vec![],
            },
            captured_at: chrono::Utc::now(),
        };
        let obs_id = store::observations::insert(&self.deps.store, &obs)
            .await
            .map_err(|e| e.to_string())?;
        self.emit(
            EventKind::ObservationCaptured,
            json!({
                "observation_id": obs_id,
                "surface_id": surface,
                "url": obs.url,
                "state_fingerprint": obs.state_fingerprint,
                "artefacts": obs.artefacts.len(),
            }),
        );
        Ok(obs_id)
    }
}

#[async_trait]
impl ToolExecutor for RuntimeExecutor {
    fn supports(&self, tool: &str) -> bool {
        matches!(
            tool,
            names::NAV
                | names::SNAPSHOT
                | names::CLICK
                | names::FILL
                | names::TYPE
                | names::SELECT
                | names::PRESS
                | names::SCROLL
                | names::WAIT_FOR
                | names::SCREENSHOT
                | names::EVALUATE
                | names::OBSERVE
                | names::NOTE
                | names::FINISH
                | names::EMIT_FINDING
                | names::GET_FINDING
                | names::GET_CLAIMS
                | names::GET_FINDINGS
                | names::GET_RUN_SUMMARY
                | names::EMIT_CLAIMS
                | names::EMIT_VERDICT
                | names::EMIT_CLAIM_VERDICT
                | names::ASK_OPERATOR
                | names::GET_SURFACE_MODEL
                | names::GET_PERSONAS
                | names::GET_JOURNEY
                | names::EMIT_JOURNEY
                | names::EMIT_TEST_FILE
                | names::EMIT_REPORT
                | names::FETCH_URL
                | names::RUN_SCANNER
                | names::SEARCH_DOCS
                | names::GET_OBSERVATION
                | names::GET_ARTEFACT
                | names::GET_CONTEXT
                | names::GET_TRACE
                | names::REPLAY_FINDING
                | names::VAULT_LOGIN
        )
    }

    async fn report_security_event(&self, kind: EventKind, payload: Value) {
        self.emit(kind, payload);
    }

    async fn record_tool_call(
        &self,
        seq: u32,
        tool: &str,
        args: &Value,
        ok: bool,
        summary: &str,
    ) {
        let Some(task_id) = self.deps.task_id else {
            return;
        };
        let secret_refs: Vec<String> = args
            .get("entry")
            .and_then(|v| v.as_str())
            .map(|e| vec![e.to_string()])
            .unwrap_or_default();
        let redacted_args = self.gateway.redact(&scrub_arg_fields(args), &secret_refs).await;
        let redacted_summary = self
            .gateway
            .redact(&json!(summary), &secret_refs)
            .await
            .as_str()
            .map(String::from)
            .unwrap_or_else(|| summary.to_string());
        let mut entry = json!({
            "seq": seq,
            "tool": tool,
            "args": redacted_args,
            "ok": ok,
            "summary": redacted_summary,
            "at": chrono::Utc::now(),
        });
        let evidence = self.last_evidence.lock().unwrap().take();
        if let Some(line) = evidence {
            entry["evidence"] = self.gateway.redact(&json!(line), &secret_refs).await;
        }
        if let Err(e) = store::tasks::append_history(&self.deps.store, task_id, &entry).await {
            tracing::warn!("failed to append task {} history: {}", task_id, e);
        }
    }

    async fn execute(&self, tool: &str, args: Value) -> Result<Value, String> {
        let (args, target_hint) = self.enforce_gateway(tool, &args).await?;
        let secret_refs: Vec<String> = args
            .get("entry")
            .and_then(|v| v.as_str())
            .map(|e| vec![e.to_string()])
            .unwrap_or_default();

        let res = if let Some(r) = self.try_execute_browser(tool, &args).await {
            r
        } else if let Some(r) = self.try_execute_state(tool, &args).await {
            r
        } else if let Some(r) = self
            .try_execute_code(tool, &args, &secret_refs, target_hint.as_deref())
            .await
        {
            r
        } else {
            Err(format!("unsupported tool: {tool}"))
        };

        if res.is_ok() && looks_at_target(tool) {
            self.observed.store(true, Ordering::Relaxed);
        }
        match res {
            Ok(mut v) => {
                if let Some(e) = evidence::Evidence::of(tool, &args, &v) {
                    let mut log = self.evidence.lock().unwrap();
                    let id = format!("E{}", log.len() + 1);
                    v["evidence"] = json!(id);
                    *self.last_evidence.lock().unwrap() = Some(format!("{id} {}", e.line()));
                    log.push(e);
                }
                Ok(self.gateway.redact(&v, &secret_refs).await)
            }
            Err(e) => Err(e),
        }
    }

    async fn report_model_outage(&self, why: Option<&str>) {
        let done = match why {
            Some(why) => store::model_outage::record(&self.deps.store, why).await,
            None => store::model_outage::clear(&self.deps.store).await,
        };
        if let Err(e) = done {
            tracing::warn!("recording whether a model answers: {e}");
        }
    }

    async fn poll_steer(&self, since_seq: i64) -> Vec<(i64, String)> {
        let Ok(events) = store::events::after(
            &self.deps.store,
            self.deps.run_id,
            since_seq,
            20,
            Some(&[EventKind::OperatorSteer]),
            None,
        )
        .await
        else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for ev in events {
            if let Some(target_role) = ev.payload.get("role").and_then(|v| v.as_str()) {
                if !target_role.trim().is_empty()
                    && !target_role.eq_ignore_ascii_case(self.deps.agent.as_str())
                {
                    continue;
                }
            }
            if let Some(target_sid) = ev.payload.get("surface_id").and_then(|v| v.as_str()) {
                if let Ok(parsed) = SurfaceId::parse(target_sid) {
                    if self.default_surface.is_some_and(|s| s != parsed) {
                        continue;
                    }
                }
            }
            if let Some(msg) = ev.payload.get("message").and_then(|v| v.as_str()) {
                let clean = msg.trim();
                if !clean.is_empty() {
                    out.push((ev.seq, clean.to_string()));
                }
            }
        }
        out
    }
}
