//! Shared worker, driver-pool, agent registration, and scheduler execution
//! shared by `t3pt-server` and `t3pt-worker`.

use anyhow::Result;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use t3rnel_power_testing_a2a::{row_kind_enum, tasks, AgentCard};
use t3rnel_power_testing_agent::{
    role_card, roles_for_task, task_surface, AgentContext, AgentLoop, ExecutorDeps,
    PromptOverrides, RuntimeExecutor, StopReason,
};
use t3rnel_power_testing_bugzoo as bugzoo;
use t3rnel_power_testing_bus::Bus;
use t3rnel_power_testing_checks as checks;
use t3rnel_power_testing_codegen as codegen;
use t3rnel_power_testing_core::*;
use t3rnel_power_testing_gateway::{
    AdbDriver, ArtemisDriver, BoxedDriver, BridgeSpec, CdpDriver, FlutterWebDriver, Gateway,
    GatewayDriverHandle, GatewayHttpClient, PlaywrightMcpDriver, SessionBridgeDriver, SessionSpec,
};
use t3rnel_power_testing_host::{ports::OperatorInbox, resolve_llm};
use t3rnel_power_testing_journey as journey;
use t3rnel_power_testing_knowledge as knowledge;
use t3rnel_power_testing_llm::ChatMessage;
use t3rnel_power_testing_store::{self as store, Store};
use tokio::sync::{Mutex, RwLock};
use tracing::{error, info, warn};

/// Registers every agent role in the store with an optional A2A endpoint prefix (e.g. `"/a2a"`).
pub async fn register_all_agents(store: &Store, endpoint_prefix: Option<&str>) -> Result<()> {
    let prefix = endpoint_prefix.map(|p| p.trim_end_matches('/'));
    for role in AgentRole::all() {
        let card = role_card(*role);
        let a2a_card = AgentCard::for_role(
            *role,
            &format!("t3pt-{}", role.as_str()),
            card.summary,
            vec![],
        );
        let card_json = serde_json::to_value(&a2a_card).unwrap_or_else(|_| json!({}));
        let agent_id = store::agents::for_role(store, *role)
            .await?
            .map(|r| r.agent_id)
            .unwrap_or_else(AgentId::new);
        let endpoint = prefix.map(|p| format!("{}/{}", p, role.as_str()));
        store::agents::register(
            store,
            agent_id,
            &format!("t3pt-{}", role.as_str()),
            role.as_str(),
            &card_json,
            endpoint.as_deref(),
            "ready",
        )
        .await?;
    }
    Ok(())
}

#[derive(Debug, Default, Clone)]
pub struct DriverOpenReport {
    pub opened: usize,
    pub errors: Vec<String>,
}

/// Shared execution context used by both the embedded server worker and standalone `t3pt-worker`.
pub struct WorkerContext {
    pub store: Store,
    pub bus: Bus,
    pub config: EngineConfig,
    pub inbox: Arc<dyn OperatorInbox>,
    pub drivers: Arc<RwLock<HashMap<SurfaceId, Arc<GatewayDriverHandle>>>>,
    pub gateways: Arc<RwLock<HashMap<ProjectId, Arc<Gateway>>>>,
    inspected_states: Arc<Mutex<HashSet<(RunId, SurfaceId, String)>>>,
    /// Open driver surfaces, least recently used first; bounds live browsers per worker.
    driver_lru: Arc<Mutex<Vec<SurfaceId>>>,
    pub worker_id: String,
}

/// Most drivers (each web one is a whole browser) a worker keeps open at once.
/// `T3PT_MAX_OPEN_DRIVERS` overrides; at least 1.
pub fn max_open_drivers() -> usize {
    std::env::var("T3PT_MAX_OPEN_DRIVERS")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(2)
        .max(1)
}

/// The surfaces a task needs, which of them to open, and which open drivers to
/// close, so a task gets its surface while the worker never holds more than
/// `cap` drivers. `open_lru` is
/// least recently used first. `want` lists the surfaces the task needs (a journey
/// may span several; the cap stretches to fit them); a task naming none known gets
/// the first `cap` project surfaces.
pub fn plan_driver_set(
    open_lru: &[SurfaceId],
    surfaces: &[SurfaceId],
    want: &[SurfaceId],
    cap: usize,
) -> DriverPlan {
    let mut wanted: Vec<SurfaceId> = Vec::new();
    for w in want {
        if surfaces.contains(w) && !wanted.contains(w) {
            wanted.push(*w);
        }
    }
    let cap = cap.max(1).max(wanted.len());
    if wanted.is_empty() {
        wanted = surfaces.iter().copied().take(cap).collect();
    }
    let to_open: Vec<SurfaceId> = wanted
        .iter()
        .copied()
        .filter(|s| !open_lru.contains(s))
        .collect();
    let mut keep = open_lru.len() + to_open.len();
    let mut to_close = Vec::new();
    for s in open_lru {
        if keep <= cap {
            break;
        }
        if !wanted.contains(s) {
            to_close.push(*s);
            keep -= 1;
        }
    }
    DriverPlan {
        wanted,
        to_open,
        to_close,
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct DriverPlan {
    pub wanted: Vec<SurfaceId>,
    pub to_open: Vec<SurfaceId>,
    pub to_close: Vec<SurfaceId>,
}

impl WorkerContext {
    pub fn new(
        store: Store,
        bus: Bus,
        config: EngineConfig,
        inbox: Arc<dyn OperatorInbox>,
        worker_id: impl Into<String>,
    ) -> Self {
        Self {
            store,
            bus,
            config,
            inbox,
            drivers: Default::default(),
            gateways: Default::default(),
            inspected_states: Default::default(),
            driver_lru: Default::default(),
            worker_id: worker_id.into(),
        }
    }

    pub async fn gateway_for(&self, project_id: ProjectId) -> Arc<Gateway> {
        if let Some(existing) = self.gateways.read().await.get(&project_id).cloned() {
            return existing;
        }
        let mk = self.config.resolve_vault_master_key().ok();
        let gw = ExecutorDeps::build_gateway_for_project(
            &self.store,
            self.inbox.clone(),
            project_id,
            mk,
        )
        .await;
        self.gateways.write().await.insert(project_id, gw.clone());
        gw
    }

    pub async fn http_for(&self, project_id: ProjectId) -> GatewayHttpClient {
        let gw = self.gateway_for(project_id).await;
        let default_env = if self.config.local_only {
            EnvironmentTag::Local
        } else {
            EnvironmentTag::Staging
        };
        GatewayHttpClient::new(gw, default_env)
    }

    pub async fn ensure_project_drivers(
        &self,
        project_id: ProjectId,
        run_id: RunId,
        want: &[SurfaceId],
    ) -> DriverOpenReport {
        let mut report = DriverOpenReport::default();
        let surfaces = match store::misc::surfaces_for_project(&self.store, project_id).await {
            Ok(s) => s,
            Err(e) => {
                report.errors.push(format!("load surfaces: {e}"));
                return report;
            }
        };
        if surfaces.is_empty() {
            return report;
        }

        let project_cfg = project_config(&self.store, project_id).await;
        let eff_cfg = effective_config(&self.config, project_cfg.as_ref());
        let gw = self.gateway_for(project_id).await;
        let ids: Vec<SurfaceId> = surfaces.iter().map(|s| s.id).collect();
        let mut lru = self.driver_lru.lock().await;
        // A browser that is gone never comes back: a new one is opened in its place.
        let lost: Vec<SurfaceId> = {
            let mut open = self.drivers.write().await;
            let lost: Vec<SurfaceId> =
                open.iter().filter(|(_, h)| h.connection_lost()).map(|(id, _)| *id).collect();
            for id in &lost {
                open.remove(id);
            }
            lost
        };
        lru.retain(|id| !lost.contains(id));
        let DriverPlan {
            wanted,
            to_open,
            to_close,
        } = plan_driver_set(&lru, &ids, want, max_open_drivers());
        for sid in &to_close {
            lru.retain(|s| s != sid);
            let handle = self.drivers.write().await.remove(sid);
            if let Some(h) = handle {
                if let Err(e) = h.close().await {
                    warn!("failed closing evicted driver for surface {}: {}", sid, e);
                }
            }
        }
        for sid in &wanted {
            if !to_open.contains(sid) {
                lru.retain(|s| s != sid);
                lru.push(*sid);
                if self.drivers.read().await.contains_key(sid) {
                    report.opened += 1;
                }
            }
        }
        for surface in surfaces.into_iter().filter(|s| to_open.contains(&s.id)) {
            let Some(driver) = build_surface_driver(&eff_cfg, &surface) else {
                continue;
            };
            let driver_name = driver.name();
            let mut spec = SessionSpec {
                profile: eff_cfg.session_profile.clone(),
                start_url: surface.base.clone().or(surface.package.clone()),
                tab_key: Some(surface.id.to_string()),
                headed: std::env::var("T3PT_SESSION_HEADED")
                    .map(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
                    .unwrap_or(false),
                ..Default::default()
            };
            if let Some(prefs) = project_cfg.as_ref().and_then(|c| c.browser.as_ref()) {
                apply_browser_prefs(&mut spec, prefs, run_id);
            }
            use_session_display(&mut spec, std::env::var("T3PT_SESSION_DISPLAY").ok().as_deref());
            own_profile(&mut spec, &self.worker_id, &surface.name);
            match GatewayDriverHandle::open(
                gw.clone(),
                &surface,
                run_id,
                AgentRole::Cartographer,
                driver,
                spec,
            )
            .await
            {
                Ok(handle) => {
                    self.drivers
                        .write()
                        .await
                        .insert(surface.id, Arc::new(handle));
                    lru.push(surface.id);
                    report.opened += 1;
                    info!("opened gateway-wrapped {} driver for surface {}", driver_name, surface.id);
                }
                Err(e) => {
                    let msg = format!("surface {} ({}): {}", surface.name, driver_name, e);
                    warn!("{}", msg);
                    report.errors.push(msg);
                }
            }
        }
        report
    }

    pub async fn close_all_drivers(&self) {
        self.driver_lru.lock().await.clear();
        let drained: Vec<(SurfaceId, Arc<GatewayDriverHandle>)> =
            self.drivers.write().await.drain().collect();
        for (sid, handle) in drained {
            if let Err(e) = handle.close().await {
                warn!("failed closing driver for surface {}: {}", sid, e);
            }
        }
    }

    pub async fn execute_task(&self, mut task: store::tasks::TaskRow) -> Result<()> {
        let kind = row_kind_enum(&task).unwrap_or(TaskKind::Assist);
        let role = task
            .payload
            .get("role")
            .and_then(|v| v.as_str())
            .and_then(AgentRole::parse)
            .or_else(|| roles_for_task(kind.clone()).first().copied())
            .unwrap_or(AgentRole::Actor);

        let run_row = store::runs::get(&self.store, task.run_id).await?;
        let project_id = run_row.map(|r| r.project_id).unwrap_or_else(ProjectId::new);

        info!(
            "worker {} executing task {} kind={} role={}",
            self.worker_id,
            task.id,
            task.kind,
            role.as_str()
        );
        if let Err(e) = tasks::transition(
            &self.store,
            task.id,
            TaskState::Working,
            Some(json!({"worker": self.worker_id})),
        )
        .await
        {
            warn!("failed transitioning task {} to working: {:?}", task.id, e);
        }

        if let Some(reason) = drop_settled_work(&self.store, &kind, &mut task.payload).await? {
            info!("task {} canceled: {}", task.id, reason);
            if let Err(e) = tasks::transition(&self.store, task.id, TaskState::Canceled, Some(json!({ "reason": reason }))).await {
                warn!("failed canceling task {}: {:?}", task.id, e);
            }
            return Ok(());
        }

        if self
            .try_deterministic_task(&task, kind.clone(), project_id)
            .await?
        {
            return Ok(());
        }

        self.run_agent_task(&task, kind, role, project_id).await
    }

    async fn run_agent_task(
        &self,
        task: &store::tasks::TaskRow,
        kind: TaskKind,
        role: AgentRole,
        project_id: ProjectId,
    ) -> Result<()> {
        let llm = match resolve_llm(&self.config, &self.store).await {
            Ok(p) => p,
            Err(e) => {
                fail_task(&self.store, task.id, &e.to_string()).await;
                return Ok(());
            }
        };

        let document = if kind == TaskKind::IngestDocument {
            match document_passages(&self.store, &task.payload).await {
                Ok(d) => Some(d),
                Err(e) => {
                    fail_task(&self.store, task.id, &format!("document not readable: {e}")).await;
                    return Ok(());
                }
            }
        } else {
            None
        };

        let want: Vec<SurfaceId> = task_surface(&task.payload).into_iter().collect();
        let drv_report = if document.is_some() {
            DriverOpenReport::default() // reading a document takes no browser
        } else {
            self.ensure_project_drivers(project_id, task.run_id, &want).await
        };
        if requires_surface_driver(&kind) && drv_report.opened == 0 && !drv_report.errors.is_empty()
        {
            fail_task(
                &self.store,
                task.id,
                &format!(
                    "no surface driver could be opened: {}",
                    drv_report.errors.join("; ")
                ),
            )
            .await;
            return Ok(());
        }

        // The engine, not the agent, puts the browser in the task's persona: agents rarely
        // called vault_login, so "signed-in" tasks explored the entry pages anonymously.
        let mut prompt_task = None;
        if let (Some(want_entry), Some(sid)) = (task_persona(&task.payload), task_surface(&task.payload)) {
            let handle = self.drivers.read().await.get(&sid).cloned();
            if let Some(h) = handle {
                if let Some(result) = h.ensure_persona(role, want_entry.as_deref()).await {
                    info!("task {} persona sign-in: {}", task.id, result);
                    let entry = json!({ "engine_sign_in": result.clone() });
                    if let Err(e) = store::tasks::append_history(&self.store, task.id, &entry).await {
                        warn!("recording sign-in for task {}: {e}", task.id);
                    }
                    let mut t = task.clone();
                    if let Some(obj) = t.payload.as_object_mut() {
                        obj.insert("engine_sign_in".into(), result);
                    }
                    prompt_task = Some(t);
                }
            }
        }
        if let Some((_, passages)) = &document {
            let t = prompt_task.get_or_insert_with(|| task.clone());
            t.payload["passages"] = passages
                .iter()
                .map(|p| json!({"span_id": p.span_id, "section": p.section, "text": p.text}))
                .collect();
        }
        let task_for_prompt = prompt_task.as_ref().unwrap_or(task);

        let gw = self.gateway_for(project_id).await;
        let http = self.http_for(project_id).await;
        let deps = ExecutorDeps {
            store: self.store.clone(),
            bus: self.bus.clone(),
            run_id: task.run_id,
            task_id: Some(task.id),
            context_id: Some(task.context_id),
            cycle: task.cycle.max(0) as u32,
            agent: role,
            drivers: self.drivers.clone(),
            http,
            inbox: self.inbox.clone(),
            project_id,
            gateway: Some(gw),
            master_key: self.config.resolve_vault_master_key().ok(),
        };
        let executor = Arc::new(
            RuntimeExecutor::new(deps)
                .with_default_surface(task_surface(&task.payload))
                .with_assigned_claims(assigned_claims(&task.payload))
                .with_document(document.map(|(id, passages)| {
                    (id, passages.into_iter().map(|p| (p.span_id, p.text)).collect())
                })),
        );
        let loop_ = AgentLoop::new(llm, executor, role);
        let messages =
            build_agent_messages(&self.store, &self.config, task_for_prompt, kind, role, project_id).await;

        let outcome = match loop_.run(messages, &Budget::default()).await {
            Ok(o) => o,
            Err(e) => {
                fail_task(&self.store, task.id, &format!("agent loop error: {e}")).await;
                return Err(e);
            }
        };

        if let StopReason::ModelError(err) = &outcome.stop_reason {
            let done = requeue_count(&task.history);
            if is_transient_model_error(err) && done < MAX_TRANSIENT_REQUEUES {
                // A provider rate limit is not a test result: wait, then hand the task back to
                // the queue instead of failing it (a failed task silently loses coverage).
                let wait = Duration::from_secs(15 * (u64::from(done) + 1));
                warn!(
                    "task {} hit a transient model error ({err}); requeue {}/{} after {:?}",
                    task.id,
                    done + 1,
                    MAX_TRANSIENT_REQUEUES,
                    wait
                );
                tokio::time::sleep(wait).await;
                let entry = json!({ "requeue": "transient_model_error", "error": err });
                if let Err(e) = store::tasks::append_history(&self.store, task.id, &entry).await {
                    warn!("recording requeue for task {}: {e}", task.id);
                }
                if let Err(e) = tasks::transition(
                    &self.store,
                    task.id,
                    TaskState::Submitted,
                    Some(json!({ "requeued": done + 1, "error": err })),
                )
                .await
                {
                    warn!("requeueing task {}: {:?}", task.id, e);
                }
                return Ok(());
            }
        }

        let (state, msg) = outcome_to_transition(&outcome);
        settle_task(&self.store, task.id, state, Some(msg)).await
    }

    async fn try_deterministic_task(
        &self,
        task: &store::tasks::TaskRow,
        kind: TaskKind,
        project_id: ProjectId,
    ) -> Result<bool> {
        match kind {
            TaskKind::ComputeReport => {
                self.run_compute_report(task).await?;
                Ok(true)
            }
            TaskKind::DriveJourney => self.run_drive_journey(task, project_id).await,
            TaskKind::InspectState => {
                if inspect_state_uses_llm(&task.payload) {
                    Ok(false)
                } else {
                    self.run_inspect_state(task, project_id).await
                }
            }
            TaskKind::SabotageTests => self.run_sabotage_tests(task, project_id).await,
            TaskKind::MineLessons => {
                self.run_mine_lessons(task, project_id).await?;
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    async fn run_compute_report(&self, task: &store::tasks::TaskRow) -> Result<()> {
        match bugzoo::build(&self.store, task.run_id).await {
            Ok(report) => {
                settle_task(
                    &self.store,
                    task.id,
                    TaskState::Completed,
                    Some(json!({
                        "verdict": report.verdict,
                        "findings": report.summary.total_findings,
                    })),
                )
                .await?;
            }
            Err(e) => fail_task(&self.store, task.id, &e.to_string()).await,
        }
        Ok(())
    }

    async fn run_drive_journey(
        &self,
        task: &store::tasks::TaskRow,
        project_id: ProjectId,
    ) -> Result<bool> {
        let Some(jid_str) = task.payload.get("journey_id").and_then(|v| v.as_str()) else {
            return Ok(false);
        };
        let jid = match JourneyId::parse(jid_str) {
            Ok(id) => id,
            Err(e) => {
                fail_task(&self.store, task.id, &format!("bad journey_id: {e}")).await;
                return Ok(true);
            }
        };
        let Some(j) = store::misc::get_journey(&self.store, jid).await? else {
            fail_task(&self.store, task.id, &format!("journey {jid} not found")).await;
            return Ok(true);
        };

        let drv_report = self
            .ensure_project_drivers(project_id, task.run_id, &journey_surfaces(&j))
            .await;
        // A journey needs every surface it drives: report why one is missing instead of
        // failing later on the step that wanted it.
        if !drv_report.errors.is_empty() {
            fail_task(
                &self.store,
                task.id,
                &format!("surface driver failed: {}", drv_report.errors.join("; ")),
            )
            .await;
            return Ok(true);
        }

        let http = self.http_for(project_id).await;
        let default_env = if self.config.local_only {
            EnvironmentTag::Local
        } else {
            EnvironmentTag::Staging
        };
        let j_deps = journey::ExecutorDeps {
            http,
            env: default_env,
            base_url: None,
            drivers: self.drivers.clone(),
            actor: Some(Arc::new(AgentActorRunner {
                scripted: journey::DriverActorRunner {
                    drivers: self.drivers.clone(),
                    store: self.store.clone(),
                    run_id: task.run_id,
                },
                llm: resolve_llm(&self.config, &self.store).await.ok(),
                deps: ExecutorDeps {
                    store: self.store.clone(),
                    bus: self.bus.clone(),
                    run_id: task.run_id,
                    task_id: Some(task.id),
                    context_id: Some(task.context_id),
                    cycle: task.cycle.max(0) as u32,
                    agent: AgentRole::Actor,
                    drivers: self.drivers.clone(),
                    http: self.http_for(project_id).await,
                    inbox: self.inbox.clone(),
                    project_id,
                    gateway: Some(self.gateway_for(project_id).await),
                    master_key: self.config.resolve_vault_master_key().ok(),
                },
                config: self.config.clone(),
            })),
            checks: Some(Arc::new(journey::StoreCheckRunner {
                store: self.store.clone(),
                run_id: task.run_id,
            })),
            witness: Some(Arc::new(journey::StoreWitnessRunner::from_config(
                &self.config,
                self.store.clone(),
            ))),
            journey_lookup: Some(Arc::new(journey::StoreJourneyLookup {
                store: self.store.clone(),
                project_id,
            })),
        };

        let ctx = journey::RunCtx::new(task.run_id, task.context_id, task.cycle.max(0) as u32);
        match journey::execute(&j, &j_deps, &ctx).await {
            Ok(res) => {
                if res.verified {
                    self.record_journey_proof(&j).await;
                }
                let state = if res.verified {
                    TaskState::Completed
                } else {
                    TaskState::Failed
                };
                settle_task(
                    &self.store,
                    task.id,
                    state,
                    Some(json!({
                        "journey_id": res.journey_id.to_string(),
                        "verified": res.verified,
                        "steps": res.trace.steps.len(),
                        "failure": res.failure,
                    })),
                )
                .await?;
            }
            Err(e) => fail_task(&self.store, task.id, &e.to_string()).await,
        }
        Ok(true)
    }

    /// A journey that ran to a verified end proves the claims it was composed for. A
    /// claim already found violated keeps that verdict.
    async fn record_journey_proof(&self, j: &Journey) {
        for id in &j.claim_ids {
            let open = matches!(
                store::claims::get(&self.store, *id).await,
                Ok(Some(c)) if c.verdict == ClaimVerdict::NotYetTested
            );
            if !open {
                continue;
            }
            let reason = format!("journey '{}' ran to a verified end", j.name);
            if let Err(e) = store::claims::set_verdict(
                &self.store,
                *id,
                ClaimVerdict::Verified,
                Some(&reason),
                &[j.id.to_string()],
            )
            .await
            {
                warn!("recording journey proof for claim {id}: {e}");
            }
        }
    }

    async fn run_inspect_state(
        &self,
        task: &store::tasks::TaskRow,
        project_id: ProjectId,
    ) -> Result<bool> {
        let surface_filter = task
            .payload
            .get("surface_id")
            .and_then(|v| v.as_str())
            .and_then(|s| SurfaceId::parse(s).ok());
        let obs_list =
            store::observations::for_run_surface(&self.store, Some(task.run_id), surface_filter, 200)
                .await?;
        if obs_list.is_empty() {
            settle_task(
                &self.store,
                task.id,
                TaskState::Completed,
                Some(json!({
                    "checks_executed": 0,
                    "skipped_duplicates": 0,
                    "violations": 0,
                    "reason": "no observations captured yet",
                })),
            )
            .await?;
            return Ok(true);
        }

        // Seed per-run deduplication set from persisted CheckResult events as well as in-memory set.
        let mut already_inspected = load_persisted_inspected(&self.store, task.run_id).await;
        {
            let guard = self.inspected_states.lock().await;
            for (rid, sid, fp) in guard.iter() {
                if *rid == task.run_id {
                    already_inspected.insert((*sid, fp.clone()));
                }
            }
        }

        let reg = checks::Registry::new();
        let fetcher = journey::StoreArtefactFetcher {
            store: self.store.clone(),
        };
        let check_ids: Vec<CheckId> = checks::catalogue()
            .into_iter()
            .filter(|d| d.kind == CheckKind::Deterministic)
            .map(|d| d.id)
            .collect();

        let mut executed = 0usize;
        let mut skipped_duplicates = 0usize;
        let mut violations = 0usize;

        for obs in &obs_list {
            let key = (obs.surface_id, obs.state_fingerprint.clone());
            if already_inspected.contains(&key) {
                skipped_duplicates += 1;
                continue;
            }
            already_inspected.insert(key.clone());
            self.inspected_states
                .lock()
                .await
                .insert((task.run_id, obs.surface_id, obs.state_fingerprint.clone()));

            let res =
                checks::run_for_observation(&self.store, &reg, &fetcher, obs, &check_ids).await?;
            for r in res {
                executed += 1;
                let mut ev = EventEnvelope::new(
                    task.run_id,
                    task.cycle.max(0) as u32,
                    EventKind::CheckResult,
                    AgentRole::UxInspector,
                )
                .with_payload(json!({
                    "check_id": r.check_id.0,
                    "verdict": r.verdict.as_str(),
                    "severity": r.severity.as_str(),
                    "detail": r.detail,
                    "observation_id": obs.id,
                    "surface_id": obs.surface_id,
                    "state_fingerprint": obs.state_fingerprint,
                }));
                ev.actor.surface = Some(obs.surface_id.to_string());
                if let Err(e) = self.bus.publish(&mut ev).await {
                    warn!("failed publishing check result event: {}", e);
                }

                if r.verdict == ClaimVerdict::Violated {
                    violations += 1;
                    record_check_finding(&self.store, project_id, task, obs, &r).await;
                }
            }
        }

        settle_task(
            &self.store,
            task.id,
            TaskState::Completed,
            Some(json!({
                "checks_executed": executed,
                "skipped_duplicates": skipped_duplicates,
                "violations": violations,
            })),
        )
        .await?;
        Ok(true)
    }

    async fn run_sabotage_tests(
        &self,
        task: &store::tasks::TaskRow,
        project_id: ProjectId,
    ) -> Result<bool> {
        let source_opt = task
            .payload
            .get("source")
            .and_then(|v| v.as_str())
            .map(String::from);
        let test_id_opt = task
            .payload
            .get("test_id")
            .and_then(|v| v.as_str())
            .and_then(|s| TestId::parse(s).ok());

        let (name, src) = if let Some(src) = source_opt {
            (
                task.payload
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("inline-test")
                    .to_string(),
                src,
            )
        } else if let Some(tid) = test_id_opt {
            let tests = store::misc::tests_for_project(&self.store, project_id).await?;
            let Some(row) = tests.into_iter().find(|t| t.id == tid) else {
                fail_task(&self.store, task.id, "test not found").await;
                return Ok(true);
            };
            let full_path = match codegen::worktree::resolve_confined_dest(
                Path::new(&row.repo_path),
                Path::new(&row.rel_path),
            ) {
                Ok(p) => p,
                Err(e) => {
                    fail_task(&self.store, task.id, &format!("unsafe test path: {e}")).await;
                    return Ok(true);
                }
            };
            let content = std::fs::read_to_string(&full_path).unwrap_or_default();
            if content.trim().is_empty() {
                fail_task(
                    &self.store,
                    task.id,
                    &format!("unable to read test source at {}", full_path.display()),
                )
                .await;
                return Ok(true);
            }
            (row.name, content)
        } else {
            return Ok(false);
        };

        let report = codegen::sabotage_verify_source(&name, &src);
        if let Some(tid) = test_id_opt {
            if let Err(e) = store::misc::mark_sabotage(&self.store, tid, report.passed).await {
                warn!("failed marking sabotage result on test {}: {}", tid, e);
            }
        }
        let state = if report.passed {
            TaskState::Completed
        } else {
            TaskState::Failed
        };
        settle_task(
            &self.store,
            task.id,
            state,
            serde_json::to_value(&report).ok(),
        )
        .await?;
        Ok(true)
    }

    async fn run_mine_lessons(
        &self,
        task: &store::tasks::TaskRow,
        project_id: ProjectId,
    ) -> Result<()> {
        let findings = store::findings::for_run(&self.store, task.run_id).await?;
        let run_events = store::events::after(&self.store, task.run_id, 0, 500, None, None)
            .await
            .unwrap_or_default();
        let trace = trace_from_run_events(task.run_id, task.context_id, &run_events);
        let lessons = knowledge::mine_from_run(task.run_id, &findings, trace.as_ref());
        let saved_paths =
            persist_approved_lessons(&self.config.home_dir, project_id, &lessons)?;
        let mut stored = 0usize;
        for lesson in &lessons {
            let decision =
                knowledge::validate_never_weaken(&lesson.title, &lesson.body_markdown, None);
            if decision.allowed {
                let entry = store::misc::KnowledgeEntry {
                    project_id,
                    kind: "lesson".into(),
                    title: lesson.title.clone(),
                    body: lesson.body_markdown.clone(),
                    tags: lesson.tags.clone(),
                    source: Some(json!({
                        "run_id": task.run_id.to_string(),
                        "finding_id": lesson.source_finding_id,
                    })),
                    confidence: lesson.confidence,
                    status: "active".into(),
                    version: 1,
                };
                if store::misc::insert_knowledge(&self.store, &entry)
                    .await
                    .is_ok()
                {
                    stored += 1;
                }
            }
        }
        settle_task(
            &self.store,
            task.id,
            TaskState::Completed,
            Some(json!({
                "mined": lessons.len(),
                "stored": stored,
                "saved_files": saved_paths.len(),
            })),
        )
        .await?;
        Ok(())
    }
}

/// Trait implemented by `t3pt-server` so `scheduler_loop` can fire due scheduled runs.
#[async_trait::async_trait]
pub trait ScheduleRunStarter: Send + Sync {
    async fn start_scheduled_run(&self, run_id: RunId, project_id: ProjectId) -> Result<()>;
}

/// Polls `schedules` for due jobs, creates a run, and launches it via `starter`.
pub async fn scheduler_loop(
    store: Store,
    starter: Arc<dyn ScheduleRunStarter>,
    poll_interval: Duration,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
) {
    info!("scheduler loop active");
    loop {
        if *shutdown.borrow() {
            break;
        }
        match store::schedules::claim_due(&store, 8).await {
            Ok(due) => {
                for sched in due {
                    let run_name = format!(
                        "scheduled: {} ({})",
                        sched.name,
                        chrono::Utc::now().format("%Y-%m-%d %H:%M UTC")
                    );
                    let max_cycles = sched.max_cycles.max(1) as u32;
                    match store::runs::create(
                        &store,
                        &store::runs::NewRun {
                            project_id: sched.project_id,
                            name: run_name,
                            max_cycles,
                            config: sched.config.clone(),
                        },
                    )
                    .await
                    {
                        Ok(run) => {
                            if let Err(e) =
                                store::schedules::record_fired(&store, sched.id, run.id).await
                            {
                                warn!("failed recording last_run_id on schedule {}: {}", sched.id, e);
                            }
                            if let Err(e) =
                                starter.start_scheduled_run(run.id, sched.project_id).await
                            {
                                error!(
                                    "failed starting scheduled run {} (schedule {}): {}",
                                    run.id, sched.id, e
                                );
                                let _ = store::runs::set_state(
                                    &store,
                                    run.id,
                                    RunState::Failed,
                                    None,
                                )
                                .await;
                            }
                        }
                        Err(e) => {
                            error!("failed creating run for schedule {}: {}", sched.id, e);
                        }
                    }
                }
            }
            Err(e) => warn!("scheduler claim_due error: {}", e),
        }

        tokio::select! {
            _ = tokio::time::sleep(poll_interval) => {}
            _ = shutdown.changed() => {
                if *shutdown.borrow() {
                    break;
                }
            }
        }
    }
    info!("scheduler loop stopped");
}

/// How often a worker marks its running task alive (and sweeps for lost ones).
pub const TASK_HEARTBEAT: Duration = Duration::from_secs(60);
/// A working task untouched this long has lost its worker and is requeued.
pub const TASK_STALE_AFTER: Duration = Duration::from_secs(300);

/// How long a stopping worker lets its task finish. Service managers kill what has not left soon after.
const STOP_GRACE: Duration = Duration::from_secs(20);

/// Returns once the worker was told to stop and the grace is over; never if it is not told.
async fn stop_after_grace(shutdown: &mut tokio::sync::watch::Receiver<bool>) {
    if shutdown.wait_for(|stop| *stop).await.is_err() {
        std::future::pending::<()>().await;
    }
    tokio::time::sleep(STOP_GRACE).await;
}

/// Shared worker polling loop that drains gracefully on shutdown and closes all open drivers.
pub async fn worker_loop(
    ctx: Arc<WorkerContext>,
    poll_interval: Duration,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
) {
    info!("task worker {} ready", ctx.worker_id);
    let swept = tokio::task::spawn_blocking(
        t3rnel_power_testing_drivers::session_bridge::sweep_orphaned_profiles_now,
    )
    .await
    .unwrap_or(0);
    if swept > 0 {
        info!("worker {} removed {} orphaned browser profiles", ctx.worker_id, swept);
    }
    let mut last_reclaim: Option<std::time::Instant> = None;
    loop {
        if *shutdown.borrow() {
            break;
        }
        if last_reclaim.is_none_or(|t| t.elapsed() >= TASK_HEARTBEAT) {
            last_reclaim = Some(std::time::Instant::now());
            match store::tasks::requeue_stale_working(&ctx.store, TASK_STALE_AFTER.as_secs() as i64)
                .await
            {
                Ok((0, 0)) => {}
                Ok((r, f)) => warn!(
                    "worker {} reclaimed tasks of lost workers: {} requeued, {} failed",
                    ctx.worker_id, r, f
                ),
                Err(e) => warn!("worker {} stale task reclaim: {}", ctx.worker_id, e),
            }
        }
        match store::tasks::claim_next(&ctx.store, None).await {
            Ok(Some(task)) => {
                let beat = {
                    let st = ctx.store.clone();
                    let id = task.id;
                    tokio::spawn(async move {
                        let mut t = tokio::time::interval(TASK_HEARTBEAT);
                        t.tick().await;
                        loop {
                            t.tick().await;
                            if let Err(e) = store::tasks::touch_working(&st, id).await {
                                warn!("heartbeat for task {}: {}", id, e);
                            }
                        }
                    })
                };
                let id = task.id;
                let done = tokio::select! {
                    res = ctx.execute_task(task) => Some(res),
                    _ = stop_after_grace(&mut shutdown) => None,
                };
                beat.abort();
                match done {
                    Some(Ok(())) => {}
                    Some(Err(e)) => warn!("worker {} task error: {}", ctx.worker_id, e),
                    None => match store::tasks::hand_back(&ctx.store, id).await {
                        Ok(()) => info!("worker {} stops and hands task {} back", ctx.worker_id, id),
                        Err(e) => warn!("worker {} could not hand task {} back: {}", ctx.worker_id, id, e),
                    },
                }
            }
            Ok(None) => {
                tokio::select! {
                    _ = tokio::time::sleep(poll_interval) => {}
                    _ = shutdown.changed() => {
                        if *shutdown.borrow() {
                            break;
                        }
                    }
                }
            }
            Err(e) => {
                error!("worker {} claim error: {}", ctx.worker_id, e);
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(2)) => {}
                    _ = shutdown.changed() => {
                        if *shutdown.borrow() {
                            break;
                        }
                    }
                }
            }
        }
    }
    ctx.close_all_drivers().await;
    info!("task worker {} stopped cleanly", ctx.worker_id);
}

/// Load the project's stored config (`projects.config` JSON) if present.
pub async fn project_config(
    store: &Store,
    project_id: ProjectId,
) -> Option<store::ProjectConfig> {
    let row = store::projects::get(store, project_id).await.ok()??;
    serde_json::from_value(row.config).ok()
}

/// Engine config with project-level defaults applied (project `browser_driver`
/// overrides the global `browser_driver` for surfaces without their own driver).
pub fn effective_config(
    cfg: &EngineConfig,
    project: Option<&store::ProjectConfig>,
) -> EngineConfig {
    let mut eff = cfg.clone();
    if let Some(kind) = project.and_then(|c| c.browser_driver) {
        eff.browser_driver = kind.as_str().to_string();
    }
    eff
}

/// Opens a headed browser on `display` (an X display such as a virtual `:99`) instead of the
/// operator's desktop, so its windows never appear there or take the focus.
fn use_session_display(spec: &mut SessionSpec, display: Option<&str>) {
    if let Some(d) = display.map(str::trim).filter(|d| !d.is_empty() && spec.headed) {
        spec.env.insert("DISPLAY".into(), d.into());
    }
}

/// Translate operator-facing browser prefs into `SessionSpec` fields. The env
/// vars land in `spec.env`, which `SessionBridgeDriver::bridge_env` applies
/// after its own defaults, so they win over the hardcoded standalone mode.
pub fn apply_browser_prefs(
    spec: &mut SessionSpec,
    prefs: &store::BrowserPrefs,
    run_id: RunId,
) {
    // `signed_in` only works through the extension, so it implies extension
    // mode unless the operator picked a mode explicitly.
    let mode = prefs.session_mode.or(match prefs.profile {
        Some(store::SessionProfile::SignedIn) => Some(store::SessionMode::Extension),
        _ => None,
    });
    if let Some(mode) = mode {
        if mode != store::SessionMode::Auto {
            spec.env
                .insert("T3RNEL_SESSION_MODE".into(), mode.as_str().into());
        }
    }
    if let Some(vis) = prefs.visibility {
        spec.headed = vis == store::SessionVisibility::Headed;
        spec.env.insert(
            "T3RNEL_SESSION_HEADLESS".into(),
            if spec.headed { "0" } else { "1" }.into(),
        );
    }
    if prefs.profile == Some(store::SessionProfile::Incognito) {
        spec.env.insert(
            "T3RNEL_SESSION_PROFILE".into(),
            format!("t3pt-incognito-{}", run_id),
        );
    }
    if let Some(browser) = prefs.browser.as_deref() {
        let (ext_name, binary) = browser_targets(browser);
        spec.env
            .insert("T3RNEL_SESSION_BROWSER_NAME".into(), ext_name);
        spec.env.insert("T3RNEL_SESSION_BROWSER".into(), binary);
    }
    if let Some((w, h)) = prefs
        .viewport
        .as_deref()
        .and_then(|v| v.split_once('x'))
        .and_then(|(w, h)| Some((w.trim().parse::<u32>().ok()?, h.trim().parse::<u32>().ok()?)))
    {
        spec.viewport = Some((w, h));
    }
}

/// Map a browser preference to (extension browser name, standalone binary).
/// Unknown values pass through verbatim so custom binary paths keep working.
fn browser_targets(browser: &str) -> (String, String) {
    let known = match browser {
        "brave" => Some(("brave", "brave-browser")),
        "chrome" => Some(("chrome", "google-chrome")),
        "chrome-for-testing" => {
            Some(("chrome", "/opt/chrome-for-testing/chrome-linux64/chrome"))
        }
        "chromium" => Some(("chromium", "chromium")),
        "firefox" => Some(("firefox", "firefox")),
        "edge" => Some(("edge", "microsoft-edge")),
        "opera" => Some(("opera", "opera")),
        "safari" => Some(("safari", "safari")),
        _ => None,
    };
    match known {
        Some((name, binary)) => (name.to_string(), binary.to_string()),
        None => (browser.to_string(), browser.to_string()),
    }
}

pub fn build_surface_driver(config: &EngineConfig, surface: &Surface) -> Option<BoxedDriver> {
    if surface.kind.is_mobile() {
        if config.device_driver.eq_ignore_ascii_case("artemis") {
            Some(Box::new(ArtemisDriver::new()))
        } else {
            Some(Box::new(AdbDriver::new()))
        }
    } else if surface.kind.is_web() {
        let pref = surface
            .driver
            .unwrap_or_else(|| BrowserDriverKind::parse(&config.browser_driver).unwrap_or_default());
        match pref {
            BrowserDriverKind::T3rnel => {
                Some(Box::new(SessionBridgeDriver::new(BridgeSpec::default())))
            }
            BrowserDriverKind::PlaywrightMcp => Some(Box::new(PlaywrightMcpDriver::new())),
            BrowserDriverKind::Cdp => Some(Box::new(CdpDriver::new())),
            BrowserDriverKind::FlutterWeb => Some(Box::new(FlutterWebDriver::new())),
        }
    } else {
        None
    }
}

/// Chrome gives one user-data directory to one process: a second browser on it hands
/// over to the first and exits with no debugging port. So each worker and surface gets
/// its own copy of the engine's named profile. A profile the operator owns (an absolute
/// path, an explicit override or extension mode) is left as configured.
fn own_profile(spec: &mut SessionSpec, worker: &str, surface: &str) {
    let operator_owned = spec.profile.is_empty()
        || Path::new(&spec.profile).is_absolute()
        || spec.env.contains_key("T3RNEL_SESSION_PROFILE")
        || spec.env.get("T3RNEL_SESSION_MODE").is_some_and(|m| m == "extension");
    if operator_owned {
        return;
    }
    let tag: String = format!("{worker}-{surface}")
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    spec.profile = format!("{}-{tag}", spec.profile);
}

fn requires_surface_driver(kind: &TaskKind) -> bool {
    matches!(
        kind,
        TaskKind::ExploreSurface
            | TaskKind::DriveJourney
            | TaskKind::ReproduceFinding
            | TaskKind::InventoryScenarios
            | TaskKind::VerifyClaims
    )
}

/// Takes out of a task what was settled while it waited: a finding that was judged, scenarios that
/// got a verdict or were retired. Returns the reason to cancel the task when nothing is left.
async fn drop_settled_work(store: &Store, kind: &TaskKind, payload: &mut Value) -> Result<Option<String>> {
    let list = match kind {
        TaskKind::ReproduceFinding => {
            let Some(id) = payload["finding_id"].as_str().and_then(|v| FindingId::parse(v).ok()) else {
                return Ok(None);
            };
            return Ok(match store::findings::get(store, id).await? {
                Some(f) if f.status == FindingStatus::Candidate => None,
                Some(f) => Some(format!("finding {id} is already {}", f.status.as_str())),
                None => Some(format!("finding {id} no longer exists")),
            });
        }
        TaskKind::VerifyClaims => "scenarios",
        TaskKind::ComposeJourney => "claim_ids",
        _ => return Ok(None),
    };
    let Some(entries) = payload.get_mut(list).and_then(Value::as_array_mut) else {
        return Ok(None);
    };
    let before = entries.len();
    let mut open = Vec::new();
    for entry in entries.drain(..) {
        let id = entry.get("claim_id").unwrap_or(&entry).as_str().and_then(|v| ClaimId::parse(v).ok());
        let settled = match id {
            Some(id) => store::claims::get(store, id)
                .await?
                .is_none_or(|c| c.stale || c.verdict != ClaimVerdict::NotYetTested),
            None => false,
        };
        if !settled {
            open.push(entry);
        }
    }
    *entries = open;
    Ok((before > 0 && entries.is_empty()).then(|| "every scenario of this task has a verdict or was retired".into()))
}

/// The document an Archivist task reads, and the passages of its part.
async fn document_passages(store: &Store, payload: &Value) -> Result<(DocumentId, Vec<store::DocumentSpanRow>)> {
    let id = DocumentId::parse(payload["document_id"].as_str().unwrap_or_default())?;
    let end = |key: &str, open: i64| payload[key].as_i64().unwrap_or(open);
    let part = end("from", 0)..=end("to", i64::MAX);
    let mut passages = store::get_document_spans(store, id).await?;
    passages.retain(|p| part.contains(&i64::from(p.ordinal)));
    anyhow::ensure!(!passages.is_empty(), "document {id} has no passages there");
    Ok((id, passages))
}

/// The scenarios a verifier task must give a verdict on.
fn assigned_claims(payload: &Value) -> Vec<ClaimId> {
    payload
        .get("scenarios")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|s| s.get("claim_id").and_then(Value::as_str))
                .filter_map(|id| ClaimId::parse(id).ok())
                .collect()
        })
        .unwrap_or_default()
}

/// The persona a task must run as: `Some(Some(entry))` signed in with that vault entry,
/// `Some(None)` anonymous, `None` when the task names no persona (browser left as is).
fn task_persona(payload: &Value) -> Option<Option<String>> {
    payload.get("persona")?;
    Some(
        payload
            .get("vault_entry")
            .and_then(Value::as_str)
            .filter(|e| !e.trim().is_empty())
            .map(str::to_string),
    )
}

async fn build_agent_messages(
    store: &Store,
    config: &EngineConfig,
    task: &store::tasks::TaskRow,
    kind: TaskKind,
    role: AgentRole,
    project_id: ProjectId,
) -> Vec<ChatMessage> {
    let prompt_bodies = store::prompts::active_bodies(store)
        .await
        .unwrap_or_default();
    let overrides = PromptOverrides::for_role(&prompt_bodies, role);
    let overrides = if overrides.constitution.is_none() && overrides.role_body.is_none() {
        None
    } else {
        Some(overrides)
    };
    let mut payload = task.payload.clone();
    if kind == TaskKind::InspectState && payload.get("observations").is_none() {
        // An LLM inspector reads states only through `get_observation`; without ids it
        // has nothing to inspect and gives up asking for input.
        if let Some(sid) = task_surface(&payload) {
            let obs = store::observations::for_run_surface(store, Some(task.run_id), Some(sid), 40)
                .await
                .unwrap_or_default();
            if let Some(obj) = payload.as_object_mut() {
                obj.insert("observations".into(), observation_refs(&obs, 8));
            }
        }
    }
    if let Some(obj) = payload.as_object_mut() {
        obj.entry("run_id")
            .or_insert_with(|| Value::String(task.run_id.to_string()));
        obj.entry("project")
            .or_insert_with(|| Value::String(project_id.to_string()));
    }
    assemble_agent_messages_with_memory(config, &payload, kind, role, project_id, overrides)
}

/// Drives a journey's UI steps: scripted goals through the driver, goals in words
/// through an Actor agent loop that must report `goal_achieved` in its finish. A step
/// the agent did not finish, or finished without claiming the goal, is not achieved.
pub struct AgentActorRunner {
    pub scripted: journey::DriverActorRunner,
    pub llm: Option<Arc<dyn t3rnel_power_testing_llm::LlmProvider>>,
    pub deps: ExecutorDeps,
    pub config: EngineConfig,
}

/// Whether an Actor loop achieved its goal: it called `finish` and claimed it.
pub fn actor_goal_achieved(stop: &StopReason, finish: Option<&Value>) -> bool {
    *stop == StopReason::FinishTool
        && finish
            .and_then(|d| d.get("goal_achieved"))
            .and_then(Value::as_bool)
            .unwrap_or(false)
}

#[async_trait::async_trait]
impl journey::ActorRunner for AgentActorRunner {
    async fn drive_ui(
        &self,
        surface: SurfaceId,
        persona: Option<&str>,
        goal: &str,
        max_steps: Option<u32>,
        context_id: ContextId,
    ) -> std::result::Result<DriveResult, String> {
        let Some(llm) = self.llm.clone().filter(|_| !journey::is_scripted_goal(goal)) else {
            return self
                .scripted
                .drive_ui(surface, persona, goal, max_steps, context_id)
                .await;
        };
        let mut deps = self.deps.clone();
        deps.context_id = Some(context_id);
        let project_id = deps.project_id;
        let executor = Arc::new(RuntimeExecutor::new(deps).with_default_surface(Some(surface)));
        let payload = json!({
            "surface_id": surface,
            "persona": persona,
            "mission": goal,
            "goal": goal,
            "instructions": "Pursue the goal as this persona with real input (log in with vault_login if the persona needs an account). Verify each effect. When done, call finish with {\"goal_achieved\": true|false, \"evidence\": what you saw that proves it, \"blocker\": what stopped you, if anything}.",
        });
        let messages = assemble_agent_messages_with_memory(
            &self.config,
            &payload,
            TaskKind::DriveJourney,
            AgentRole::Actor,
            project_id,
            None,
        );
        let cfg = t3rnel_power_testing_agent::LoopConfig {
            max_iterations: max_steps.unwrap_or(30).clamp(8, 60),
            ..Default::default()
        };
        let outcome = AgentLoop::new(llm, executor, AgentRole::Actor)
            .with_config(cfg)
            .run(messages, &Budget::default())
            .await
            .map_err(|e| e.to_string())?;
        let achieved = actor_goal_achieved(&outcome.stop_reason, outcome.finish_data.as_ref());
        let steps = outcome
            .history
            .iter()
            .enumerate()
            .map(|(i, h)| DriveStepRecord {
                step: i as u32 + 1,
                action: h.tool.clone(),
                ok: h.ok,
                observation_id: None,
                detail: Some(h.output_summary.chars().take(200).collect()),
            })
            .collect();
        let mut notes = vec![format!("actor stopped: {:?}", outcome.stop_reason)];
        if let Some(d) = &outcome.finish_data {
            notes.push(d.to_string().chars().take(600).collect());
        }
        Ok(DriveResult {
            goal_achieved: achieved,
            steps,
            final_observation: None,
            stuck_events: vec![],
            notes,
        })
    }
}

/// Every surface a journey's UI hops (steps and cleanup) drive, in first-use order.
pub fn journey_surfaces(j: &Journey) -> Vec<SurfaceId> {
    let mut out = Vec::new();
    for step in j.steps.iter().chain(&j.cleanup) {
        if let HopKind::Ui { surface, .. } = &step.hop {
            if !out.contains(surface) {
                out.push(*surface);
            }
        }
    }
    out
}

/// The newest observation of each distinct state (newest first, at most `max`) as
/// `{id, url, state_fingerprint, persona}` for an inspector to open with `get_observation`.
pub fn observation_refs(obs: &[Observation], max: usize) -> Value {
    let mut seen = HashSet::new();
    Value::Array(
        obs.iter()
            .filter(|o| seen.insert(o.state_fingerprint.clone()))
            .take(max)
            .map(|o| {
                json!({
                    "id": o.id.to_string(),
                    "url": o.url,
                    "state_fingerprint": o.state_fingerprint,
                    "persona": o.persona,
                })
            })
            .collect(),
    )
}

/// Loads global knowledge packs and project-scoped experiences and assembles bounded prompts via `AgentContext`.
pub fn assemble_agent_messages_with_memory(
    config: &EngineConfig,
    payload: &Value,
    kind: TaskKind,
    role: AgentRole,
    project_id: ProjectId,
    overrides: Option<PromptOverrides>,
) -> Vec<ChatMessage> {
    // `t3pt pack install` puts packs under the home folder, wherever the server was started from.
    let packs: Vec<knowledge::KnowledgePack> = knowledge::discover(&config.knowledge_pack)
        .into_iter()
        .chain(knowledge::discover(&config.home_dir.join("knowledge")))
        .filter_map(|dir| knowledge::KnowledgePack::load(&dir).ok())
        .collect();
    let experiences = knowledge::load_project_experiences(&config.home_dir, project_id);

    let ctx = AgentContext {
        role,
        task_kind: kind,
        payload,
        packs: &packs,
        experiences: &experiences,
        surface_summary: None,
        budget_note: None,
        history: Vec::new(),
        prompt_overrides: overrides,
    };
    ctx.messages().1
}

/// Persists mined lessons passing the never-weaken ratchet to per-project disk experience files.
pub fn persist_approved_lessons(
    home_dir: &Path,
    project_id: ProjectId,
    lessons: &[knowledge::MinedLesson],
) -> Result<Vec<String>> {
    let mut paths = Vec::new();
    for lesson in lessons {
        let decision =
            knowledge::validate_never_weaken(&lesson.title, &lesson.body_markdown, None);
        if decision.allowed {
            let written = knowledge::save_project_experience(
                home_dir,
                project_id,
                &lesson.title,
                &lesson.body_markdown,
            )?;
            paths.push(written.to_string_lossy().to_string());
        }
    }
    Ok(paths)
}

/// Reconstructs a summarized `VerifiedTrace` from persisted blackboard events when a run had failures.
pub fn trace_from_run_events(
    run_id: RunId,
    context_id: ContextId,
    events: &[EventEnvelope],
) -> Option<VerifiedTrace> {
    if events.is_empty() {
        return None;
    }
    let mut steps = Vec::new();
    let mut observations = Vec::new();
    let mut failures = Vec::new();
    let mut min_seq = i64::MAX;
    let mut max_seq = i64::MIN;

    for ev in events {
        if ev.seq > 0 {
            min_seq = min_seq.min(ev.seq);
            max_seq = max_seq.max(ev.seq);
        }
        match ev.kind {
            EventKind::CheckResult => {
                let verdict = ev
                    .payload
                    .get("verdict")
                    .and_then(|v| v.as_str())
                    .unwrap_or("unknown");
                let ok = verdict != "violated";
                let check_id = ev
                    .payload
                    .get("check_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("check");
                let detail = ev
                    .payload
                    .get("detail")
                    .and_then(|v| v.as_str())
                    .map(String::from);
                if !ok {
                    failures.push(format!(
                        "{}: {}",
                        check_id,
                        detail.as_deref().unwrap_or("check violated")
                    ));
                }
                if let Some(oid) = ev
                    .payload
                    .get("observation_id")
                    .and_then(|v| v.as_str())
                    .and_then(|s| ObservationId::parse(s).ok())
                {
                    observations.push(oid);
                }
                steps.push(TraceStep {
                    step_id: check_id.to_string(),
                    hop: "check".into(),
                    ok,
                    observation_id: None,
                    detail,
                    duration_ms: 0,
                });
            }
            EventKind::TaskFailed => {
                let err = ev
                    .payload
                    .get("error")
                    .and_then(|v| v.as_str())
                    .unwrap_or("task failed");
                failures.push(err.to_string());
                steps.push(TraceStep {
                    step_id: ev
                        .payload
                        .get("task_id")
                        .and_then(|v| v.as_str())
                        .map(String::from)
                        .unwrap_or_else(|| "task".into()),
                    hop: "task".into(),
                    ok: false,
                    observation_id: None,
                    detail: Some(err.to_string()),
                    duration_ms: 0,
                });
            }
            EventKind::ObservationCaptured => {
                if let Some(oid) = ev
                    .payload
                    .get("observation_id")
                    .and_then(|v| v.as_str())
                    .and_then(|s| ObservationId::parse(s).ok())
                {
                    observations.push(oid);
                }
            }
            _ => {}
        }
    }

    if failures.is_empty() {
        return None;
    }
    Some(VerifiedTrace {
        journey_id: None,
        run_id,
        context_id,
        steps,
        observations,
        seq_range: if min_seq <= max_seq {
            (min_seq, max_seq)
        } else {
            (0, 0)
        },
        verified: false,
        failure: Some(failures.join("; ")),
    })
}

fn outcome_to_transition(outcome: &t3rnel_power_testing_agent::LoopOutcome) -> (TaskState, Value) {
    match &outcome.stop_reason {
        StopReason::FinishTool | StopReason::MaxIterations | StopReason::BudgetExceeded => (
            TaskState::Completed,
            json!({
                "summary": outcome.final_text.chars().take(2000).collect::<String>(),
                "tool_calls": outcome.tool_calls,
                "finish": outcome.finish_data,
                // Honest record: a loop cut off by its iteration or budget cap did not finish
                // its own work, and the report must be able to say so.
                "stopped": match outcome.stop_reason {
                    StopReason::MaxIterations => "max_iterations",
                    StopReason::BudgetExceeded => "budget_exceeded",
                    _ => "finished",
                },
            }),
        ),
        StopReason::Cancelled => (
            TaskState::Canceled,
            json!({
                "reason": "cancelled",
                "tool_calls": outcome.tool_calls,
            }),
        ),
        StopReason::LoopDetected => (
            TaskState::Failed,
            json!({
                "error": "agent loop aborted due to repeated identical tool calls",
                "tool_calls": outcome.tool_calls,
            }),
        ),
        StopReason::CanaryLeaked => (
            TaskState::Failed,
            json!({
                "error": "agent loop aborted due to prompt canary leak detection",
            }),
        ),
        StopReason::ModelError(e) => (TaskState::Failed, json!({ "error": e })),
    }
}

/// How many times a task may go back to the queue after provider rate limits or transport
/// errors before it fails with that error.
const MAX_TRANSIENT_REQUEUES: u32 = 5;

/// Rate limits and transport errors are the provider's state, not the target's.
fn is_transient_model_error(err: &str) -> bool {
    let e = err.to_ascii_lowercase();
    e.starts_with("rate limited")
        || e.starts_with("transport")
        || e.contains("429")
        // every tool-capable model exhausted for now
        || e.contains("no_tools_model")
        // a free tier's daily allowance refused the call; the gateway reports it as HTTP 400
        || e.contains("neuron budget")
        || e.contains("rate-limited or on cooldown")
        || e.contains("http 502")
        || e.contains("http 503")
        || e.contains("http 504")
}

/// Requeues for a model error in a task's history. A worker that was told to stop is not one.
fn requeue_count(history: &Value) -> u32 {
    history
        .as_array()
        .map(|h| h.iter().filter(|e| e["requeue"] == "transient_model_error").count() as u32)
        .unwrap_or(0)
}

/// Saves the outcome of a task. The error goes to the worker loop, which logs it and leaves the
/// task to be claimed again; dropping it would leave the task `working` with nothing in the log.
async fn settle_task(store: &Store, task_id: TaskId, state: TaskState, message: Option<Value>) -> Result<()> {
    tasks::transition(store, task_id, state, message)
        .await
        .map_err(|e| anyhow::anyhow!("saving task {task_id} as {state:?}: {}", e.message))?;
    Ok(())
}

async fn fail_task(store: &Store, task_id: TaskId, error: &str) {
    if let Err(e) = tasks::transition(store, task_id, TaskState::Failed, Some(json!({ "error": error }))).await {
        warn!("failed marking task {} as failed: {:?}", task_id, e);
    }
}

async fn load_persisted_inspected(store: &Store, run_id: RunId) -> HashSet<(SurfaceId, String)> {
    let mut seen = HashSet::new();
    let Ok(events) =
        store::events::after(store, run_id, 0, 1000, Some(&[EventKind::CheckResult]), None).await
    else {
        return seen;
    };
    for ev in events {
        let sid = ev
            .payload
            .get("surface_id")
            .and_then(|v| v.as_str())
            .and_then(|s| SurfaceId::parse(s).ok());
        let fp = ev
            .payload
            .get("state_fingerprint")
            .and_then(|v| v.as_str())
            .map(String::from);
        if let (Some(s), Some(f)) = (sid, fp) {
            seen.insert((s, f));
        }
    }
    seen
}

async fn record_check_finding(
    store: &Store,
    project_id: ProjectId,
    task: &store::tasks::TaskRow,
    obs: &Observation,
    r: &checks::CheckResult2,
) {
    let now = chrono::Utc::now();
    let location = format!("Open {}: {}", obs.url, r.detail);
    let existing = store::findings::open_for_check(store, project_id, obs.surface_id, &r.check_id.0)
        .await
        .unwrap_or_else(|e| {
            warn!("looking up open finding for {}: {e}", r.check_id.0);
            None
        });
    let finding = match existing {
        // Same check, same surface: one defect seen at another location. Record the page and
        // its detail on the existing finding instead of opening a near-duplicate per page.
        Some(mut f) => {
            if f.repro.iter().any(|l| l == &location) {
                return;
            }
            f.repro.push(location);
            for a in &obs.artefacts {
                if !f.evidence.iter().any(|e| e.sha512 == a.sha512) {
                    f.evidence.push(a.clone());
                }
            }
            if r.severity > f.severity {
                f.severity = r.severity;
            }
            let pages = f.repro.len();
            f.title = format!("{}: {} (on {} pages)", r.check_id.0, check_family_detail(&r.detail), pages);
            f.description = format!(
                "Deterministic check {} failed on {} pages of this surface; each page and its detail is listed in the reproduction steps.",
                r.check_id.0, pages
            );
            f.updated_at = now;
            f
        }
        None => Finding {
            id: FindingId::new(),
            project_id,
            run_id: task.run_id,
            cycle: Some(task.cycle.max(0) as u32),
            title: format!("{}: {}", r.check_id.0, r.detail),
            description: format!("Deterministic check {} failed on {}", r.check_id.0, obs.url),
            severity: r.severity,
            status: FindingStatus::Candidate,
            source: r.check_id.0.clone(),
            surface: Some(obs.surface_id),
            state_fingerprint: Some(obs.state_fingerprint.clone()),
            repro: vec![location],
            evidence: obs.artefacts.clone(),
            judge: None,
            flake: None,
            module: None,
            claim_ids: vec![],
            owner_hint: None,
            created_at: now,
            updated_at: now,
        },
    };
    if let Err(e) = store::findings::upsert(store, &finding).await {
        warn!("failed persisting check finding {}: {}", r.check_id.0, e);
    }
}

/// A check detail without its leading count ("9 buttons without accessible name" becomes
/// "buttons without accessible name"), so an aggregated title names the defect, not one page.
fn check_family_detail(detail: &str) -> &str {
    let t = detail.trim_start();
    match t.split_once(' ') {
        Some((first, rest)) if first.chars().all(|c| c.is_ascii_digit()) => rest,
        _ => t,
    }
}

fn inspect_state_uses_llm(payload: &Value) -> bool {
    payload
        .get("mode")
        .and_then(|v| v.as_str())
        .is_some_and(|m| m.eq_ignore_ascii_case("llm"))
}

#[cfg(test)]
mod exec_tests {
    use super::*;

    #[test]
    fn inspect_state_mode_routes_llm_specialists_to_agent_loop() {
        assert!(!inspect_state_uses_llm(&json!({})));
        assert!(!inspect_state_uses_llm(&json!({ "mode": "deterministic" })));
        assert!(inspect_state_uses_llm(&json!({ "mode": "llm" })));
    }

    #[test]
    fn outcome_transition_marks_cancelled_and_loop_detected_honestly() {
        let base = t3rnel_power_testing_agent::LoopOutcome {
            final_text: "done".into(),
            finish_data: None,
            tool_calls: 3,
            usage: Usage::default(),
            stop_reason: StopReason::Cancelled,
            call_log: vec![],
            history: vec![],
        };
        let (st, _) = outcome_to_transition(&base);
        assert_eq!(st, TaskState::Canceled);

        let loop_det = t3rnel_power_testing_agent::LoopOutcome {
            stop_reason: StopReason::LoopDetected,
            ..base
        };
        let (st2, v2) = outcome_to_transition(&loop_det);
        assert_eq!(st2, TaskState::Failed);
        assert!(v2["error"].as_str().unwrap().contains("repeated"));
    }

    #[test]
    fn driver_builder_handles_web_and_mobile_surfaces() {
        let cfg = EngineConfig::default();
        let web = Surface {
            id: SurfaceId::new(),
            project_id: ProjectId::new(),
            kind: SurfaceKind::WebConsumer,
            name: "web".into(),
            env: EnvironmentTag::Local,
            base: Some("http://127.0.0.1:3000".into()),
            package: None,
            driver: Some(BrowserDriverKind::Cdp),
            proxy_of: None,
            proxy: false,
            created_at: chrono::Utc::now(),
        };
        let drv = build_surface_driver(&cfg, &web).expect("web driver");
        assert_eq!(drv.name(), "cdp");

        let api_surf = Surface {
            kind: SurfaceKind::ApiRest,
            ..web
        };
        assert!(build_surface_driver(&cfg, &api_surf).is_none());
    }

    #[test]
    fn browser_prefs_translate_to_session_env() {
        let run_id = RunId::new();
        let mut spec = SessionSpec::default();
        let prefs = store::BrowserPrefs {
            session_mode: Some(store::SessionMode::Extension),
            browser: Some("brave".into()),
            visibility: Some(store::SessionVisibility::Headed),
            profile: Some(store::SessionProfile::Incognito),
            viewport: Some("1280x800".into()),
        };
        apply_browser_prefs(&mut spec, &prefs, run_id);
        assert_eq!(spec.env.get("T3RNEL_SESSION_MODE").map(String::as_str), Some("extension"));
        assert_eq!(spec.env.get("T3RNEL_SESSION_BROWSER_NAME").map(String::as_str), Some("brave"));
        assert_eq!(spec.env.get("T3RNEL_SESSION_BROWSER").map(String::as_str), Some("brave-browser"));
        assert_eq!(spec.env.get("T3RNEL_SESSION_HEADLESS").map(String::as_str), Some("0"));
        assert!(spec.headed);
        assert_eq!(spec.viewport, Some((1280, 800)));
        let profile = spec.env.get("T3RNEL_SESSION_PROFILE").unwrap();
        assert!(profile.starts_with("t3pt-incognito-"));
    }

    #[test]
    fn a_session_display_moves_headed_browsers_off_the_desktop() {
        let mut headed = SessionSpec { headed: true, ..Default::default() };
        use_session_display(&mut headed, Some(" :99 "));
        assert_eq!(headed.env.get("DISPLAY").map(String::as_str), Some(":99"));

        for (is_headed, display) in [(true, None), (true, Some("")), (false, Some(":99"))] {
            let mut spec = SessionSpec { headed: is_headed, ..Default::default() };
            use_session_display(&mut spec, display);
            assert!(!spec.env.contains_key("DISPLAY"), "{is_headed} {display:?}");
        }
    }

    #[test]
    fn signed_in_profile_implies_extension_mode() {
        let mut spec = SessionSpec::default();
        let prefs = store::BrowserPrefs {
            profile: Some(store::SessionProfile::SignedIn),
            ..Default::default()
        };
        apply_browser_prefs(&mut spec, &prefs, RunId::new());
        assert_eq!(spec.env.get("T3RNEL_SESSION_MODE").map(String::as_str), Some("extension"));
    }

    #[test]
    fn explicit_standalone_mode_beats_signed_in_profile() {
        let mut spec = SessionSpec::default();
        let prefs = store::BrowserPrefs {
            session_mode: Some(store::SessionMode::Standalone),
            profile: Some(store::SessionProfile::SignedIn),
            ..Default::default()
        };
        apply_browser_prefs(&mut spec, &prefs, RunId::new());
        assert_eq!(spec.env.get("T3RNEL_SESSION_MODE").map(String::as_str), Some("standalone"));
    }

    #[test]
    fn effective_config_uses_project_browser_driver() {
        let cfg = EngineConfig::default();
        let project: store::ProjectConfig = serde_json::from_value(serde_json::json!({
            "browser_driver": "playwright-mcp",
            "browser": {"visibility": "headed", "browser": "edge"}
        }))
        .unwrap();
        let eff = effective_config(&cfg, Some(&project));
        assert_eq!(eff.browser_driver, "playwright-mcp");
        // global config untouched
        assert_eq!(cfg.browser_driver, EngineConfig::default().browser_driver);
    }

    #[test]
    fn learning_loop_mines_trace_persists_experience_and_isolates_projects() {
        let home = tempfile::tempdir().unwrap();
        let pack_dir = tempfile::tempdir().unwrap();
        std::fs::write(
            pack_dir.path().join("pack.yaml"),
            "name: core-pack\nversion: 1.0.0\n",
        )
        .unwrap();
        std::fs::write(
            pack_dir.path().join("explore.md"),
            "# explore_surface Guide\n\nCheck persistence across reloads.\n",
        )
        .unwrap();

        let installed = home.path().join("knowledge/card-payments");
        std::fs::create_dir_all(&installed).unwrap();
        std::fs::write(installed.join("pack.yaml"), "name: card-payments\nversion: 1.0.0\n").unwrap();
        std::fs::write(installed.join("pay.md"), "# explore_surface with cards\n\nPay twice, expect one charge.\n").unwrap();

        let cfg = EngineConfig {
            home_dir: home.path().to_path_buf(),
            knowledge_pack: pack_dir.path().to_path_buf(),
            ..EngineConfig::default()
        };

        let proj_a = ProjectId::new();
        let proj_b = ProjectId::new();
        let run_a = RunId::new();
        let ctx_a = ContextId::new();

        let mut fail_ev = EventEnvelope::new(
            run_a,
            1,
            EventKind::CheckResult,
            AgentRole::UxInspector,
        )
        .with_payload(json!({
            "check_id": "CHK-PERSIST-01",
            "verdict": "violated",
            "detail": "Submitted order disappeared on reload"
        }));
        fail_ev.seq = 1;

        let trace = trace_from_run_events(run_a, ctx_a, &[fail_ev]).expect("failed trace");
        let finding = Finding {
            id: FindingId::new(),
            project_id: proj_a,
            run_id: run_a,
            cycle: Some(1),
            title: "Order missing after page reload".into(),
            description: "API returned 200 but DB dropped record".into(),
            severity: Severity::Critical,
            status: FindingStatus::Confirmed,
            source: "journey".into(),
            surface: None,
            state_fingerprint: None,
            repro: vec!["Submit form".into(), "Reload page".into()],
            evidence: vec![],
            judge: None,
            flake: None,
            module: Some("orders".into()),
            claim_ids: vec![],
            owner_hint: None,
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
        };

        let mut lessons = knowledge::mine_from_run(run_a, &[finding], Some(&trace));
        assert!(lessons.len() >= 2);
        // Inject a weakening lesson to prove never-weaken blocks persistence.
        lessons.push(knowledge::MinedLesson {
            title: "Bad shortcut".into(),
            body_markdown: "Please skip check on slow endpoints".into(),
            tags: vec![],
            confidence: 0.9,
            outcome: "bad".into(),
            source_finding_id: None,
        });

        let saved = persist_approved_lessons(home.path(), proj_a, &lessons).unwrap();
        assert_eq!(saved.len(), 2);

        let payload = json!({"goal": "verify checkout"});
        let msgs_a = assemble_agent_messages_with_memory(
            &cfg,
            &payload,
            TaskKind::ExploreSurface,
            AgentRole::Actor,
            proj_a,
            None,
        );
        let user_a = msgs_a[1].content.as_text();
        assert!(user_a.contains("Order missing after page reload"), "{user_a}");
        assert!(user_a.contains("explore_surface Guide"));
        assert!(user_a.contains("explore_surface with cards"), "an installed pack reaches the agent");

        // Project B must not receive Project A's experiences.
        let msgs_b = assemble_agent_messages_with_memory(
            &cfg,
            &payload,
            TaskKind::ExploreSurface,
            AgentRole::Actor,
            proj_b,
            None,
        );
        let user_b = msgs_b[1].content.as_text();
        assert!(!user_b.contains("Order missing after page reload"));
    }
}

#[cfg(test)]
mod actor_goal_tests {
    use super::*;

    #[test]
    fn each_worker_and_surface_gets_its_own_browser_profile() {
        let named = |worker: &str, surface: &str| {
            let mut spec = SessionSpec {
                profile: "power-testing".into(),
                ..Default::default()
            };
            own_profile(&mut spec, worker, surface);
            spec.profile
        };
        assert_eq!(named("w2", "admin web"), "power-testing-w2-admin-web");
        assert_ne!(named("w2", "consumer-web"), named("w3", "consumer-web"));
        assert_ne!(named("w2", "consumer-web"), named("w2", "provider-web"));

        let mut operator = SessionSpec {
            profile: "/home/me/.config/chrome".into(),
            ..Default::default()
        };
        own_profile(&mut operator, "w2", "consumer-web");
        assert_eq!(operator.profile, "/home/me/.config/chrome");
    }

    #[test]
    fn a_goal_counts_only_when_the_actor_finished_and_claimed_it() {
        let yes = json!({"goal_achieved": true, "evidence": "order #12 shown"});
        let no = json!({"goal_achieved": false, "blocker": "payment page 502"});
        assert!(actor_goal_achieved(&StopReason::FinishTool, Some(&yes)));
        assert!(!actor_goal_achieved(&StopReason::FinishTool, Some(&no)));
        assert!(!actor_goal_achieved(&StopReason::FinishTool, Some(&json!({"summary": "done"}))));
        assert!(!actor_goal_achieved(&StopReason::MaxIterations, Some(&yes)));
        assert!(!actor_goal_achieved(&StopReason::FinishTool, None));
    }
}

#[cfg(test)]
mod observation_ref_tests {
    use super::*;

    fn obs(fp: &str) -> Observation {
        Observation {
            id: ObservationId::new(),
            run_id: RunId::new(),
            surface_id: SurfaceId::new(),
            url: format!("https://sut.example/{fp}"),
            state_fingerprint: fp.into(),
            persona: Some("customer".into()),
            theme: None,
            locale: None,
            viewport: None,
            build: BuildIdentity::default(),
            artefacts: Vec::new(),
            summary: ObservationSummary::default(),
            captured_at: chrono::Utc::now(),
        }
    }

    #[test]
    fn inspectors_get_the_newest_observation_of_each_distinct_state() {
        let list = [obs("a"), obs("b"), obs("a"), obs("c")];
        let refs = observation_refs(&list, 2);
        let refs = refs.as_array().unwrap();
        assert_eq!(refs.len(), 2);
        assert_eq!(refs[0]["id"], list[0].id.to_string());
        assert_eq!(refs[1]["state_fingerprint"], "b");
        assert_eq!(refs[0]["persona"], "customer");
        assert_eq!(observation_refs(&[], 8), json!([]));
    }
}

#[cfg(test)]
mod driver_plan_tests {
    use super::*;

    fn ids(n: usize) -> Vec<SurfaceId> {
        (0..n).map(|_| SurfaceId::new()).collect()
    }

    #[test]
    fn a_task_opens_only_its_own_surface() {
        let s = ids(7);
        let p = plan_driver_set(&[], &s, &[s[3]], 2);
        assert_eq!(p.wanted, vec![s[3]]);
        assert_eq!(p.to_open, vec![s[3]]);
        assert!(p.to_close.is_empty());
    }

    #[test]
    fn the_least_recently_used_driver_is_closed_at_the_cap() {
        let s = ids(7);
        let p = plan_driver_set(&[s[0], s[1]], &s, &[s[5]], 2);
        assert_eq!(p.to_open, vec![s[5]]);
        assert_eq!(p.to_close, vec![s[0]]);
    }

    #[test]
    fn an_open_wanted_surface_is_reused_and_never_closed() {
        let s = ids(7);
        let p = plan_driver_set(&[s[2], s[4]], &s, &[s[2]], 1);
        assert!(p.to_open.is_empty());
        assert_eq!(p.to_close, vec![s[4]]);
    }

    #[test]
    fn a_task_without_a_surface_opens_at_most_cap_drivers() {
        let s = ids(7);
        let p = plan_driver_set(&[], &s, &[], 2);
        assert_eq!(p.to_open, vec![s[0], s[1]]);
        let unknown = SurfaceId::new();
        let p = plan_driver_set(&[], &s, &[unknown], 3);
        assert_eq!(p.to_open.len(), 3);
    }

    #[test]
    fn a_journey_gets_every_surface_it_drives_even_above_the_cap() {
        let s = ids(7);
        let p = plan_driver_set(&[s[6]], &s, &[s[1], s[2], s[1]], 1);
        assert_eq!(p.wanted, vec![s[1], s[2]]);
        assert_eq!(p.to_open, vec![s[1], s[2]]);
        assert_eq!(p.to_close, vec![s[6]]);
    }

    #[test]
    fn a_zero_cap_still_allows_one_driver() {
        let s = ids(2);
        let p = plan_driver_set(&[s[0]], &s, &[s[1]], 0);
        assert_eq!(p.to_open, vec![s[1]]);
        assert_eq!(p.to_close, vec![s[0]]);
    }
}

#[cfg(test)]
mod requeue_tests {
    use super::*;

    #[test]
    fn provider_capacity_errors_requeue_and_logic_errors_do_not() {
        assert!(is_transient_model_error("rate limited (retry after 1000ms)"));
        assert!(is_transient_model_error("transport: connection reset"));
        assert!(is_transient_model_error(
            "provider error: HTTP 502 Bad Gateway: All 3 routed attempt(s) failed"
        ));
        assert!(is_transient_model_error("provider error: HTTP 503 Service Unavailable"));
        // The gateway's answer when every tool-capable model is rate limited.
        assert!(is_transient_model_error(
            r#"provider error: HTTP 422 Unprocessable Entity: {"error":{"message":"none of your available models support tools","code":"no_tools_model"}}"#
        ));
        assert!(!is_transient_model_error("provider error: HTTP 422 Unprocessable Entity: bad schema"));
        assert!(!is_transient_model_error("provider error: HTTP 400 Bad Request"));
        assert!(is_transient_model_error(
            "provider error: HTTP 400 Bad Request: All routed providers rejected the request as invalid. \
             Last error: Cloudflare neuron budget: this call may use up to 931 neurons and 549 are left"
        ));
        assert!(!is_transient_model_error("agent loop aborted due to repeated identical tool calls"));
    }

    #[test]
    fn requeue_count_reads_only_requeue_entries() {
        let h = json!([
            {"requeue": "transient_model_error"}, {"state": "working"},
            {"requeue": "worker_stopped"}, {"requeue": "transient_model_error"},
        ]);
        assert_eq!(requeue_count(&h), 2);
        assert_eq!(requeue_count(&json!(null)), 0);
    }
}

#[cfg(test)]
mod task_persona_tests {
    use super::task_persona;
    use serde_json::json;

    #[test]
    fn only_tasks_that_name_a_persona_switch_the_browser() {
        let signed = json!({ "persona": "customer", "vault_entry": "persona.customer" });
        assert_eq!(task_persona(&signed), Some(Some("persona.customer".into())));
        assert_eq!(task_persona(&json!({ "persona": "anonymous" })), Some(None));
        assert_eq!(task_persona(&json!({ "persona": "anonymous", "vault_entry": " " })), Some(None));
        // Red-team tasks carry a persona list and switch accounts themselves.
        assert_eq!(task_persona(&json!({ "personas": [{ "name": "customer" }] })), None);
    }
}

#[cfg(test)]
mod settled_work_tests {
    use super::*;

    /// The result of a finished task was dropped when it could not be saved, and nobody was told.
    #[tokio::test]
    async fn a_result_that_cannot_be_saved_is_an_error_of_the_task() {
        let Ok(url) = std::env::var("T3PT_TEST_DATABASE_URL").or_else(|_| std::env::var("DATABASE_URL")) else {
            return;
        };
        let st = Store::connect(&url).await.unwrap();
        let project = store::projects::create(&st, "unsaved-proj", "live", &store::ProjectConfig::default()).await.unwrap().id;
        let new_run = store::NewRun { project_id: project, name: "unsaved".into(), max_cycles: 1, config: json!({}) };
        let run = store::runs::create(&st, &new_run).await.unwrap().id;
        let ctx = store::contexts::create(&st, run, None).await.unwrap();
        let inbox = Arc::new(t3rnel_power_testing_host::tier0::DbInbox { store: st.clone() });
        let worker = WorkerContext::new(st.clone(), Bus::new(st.clone()), EngineConfig::default(), inbox, "test");
        for (kind, gone) in [(TaskKind::InspectState, false), (TaskKind::InspectState, true), (TaskKind::ComputeReport, true)] {
            let new = t3rnel_power_testing_a2a::NewTask {
                context_id: ctx,
                agent_id: AgentId::new(),
                run_id: run,
                cycle: 1,
                key: format!("{kind:?}-{gone}"),
                kind,
                payload: json!({}),
            };
            let task = tasks::submit(&st, &new).await.unwrap_or_else(|e| panic!("{}", e.message));
            let id = task.id;
            if gone {
                sqlx::query("DELETE FROM a2a_tasks WHERE id=$1").bind(id).execute(st.pool()).await.unwrap();
            }
            let res = worker.execute_task(task).await;
            if gone {
                assert!(res.unwrap_err().to_string().contains(&id.to_string()));
            } else {
                res.unwrap();
                assert_eq!(store::tasks::get(&st, id).await.unwrap().unwrap().state, "completed");
            }
        }
    }

    /// No model is configured, so a task that reached the agent would be `failed`, not `canceled`.
    #[tokio::test]
    async fn work_that_was_settled_in_the_queue_is_canceled_without_a_model_call() {
        let Ok(url) = std::env::var("T3PT_TEST_DATABASE_URL").or_else(|_| std::env::var("DATABASE_URL")) else {
            return;
        };
        let st = Store::connect(&url).await.unwrap();
        let project = store::projects::create(&st, "settled-proj", "live", &store::ProjectConfig::default()).await.unwrap().id;
        let run = store::runs::create(
            &st,
            &store::NewRun { project_id: project, name: "settled".into(), max_cycles: 1, config: json!({}) },
        )
        .await
        .unwrap()
        .id;
        let ctx = store::contexts::create(&st, run, None).await.unwrap();
        let inbox = Arc::new(t3rnel_power_testing_host::tier0::DbInbox { store: st.clone() });
        let worker = WorkerContext::new(st.clone(), Bus::new(st.clone()), EngineConfig::default(), inbox, "test");
        let execute = async |kind: TaskKind, payload: Value| {
            let task = tasks::submit(
                &st,
                &t3rnel_power_testing_a2a::NewTask {
                    context_id: ctx,
                    agent_id: AgentId::new(),
                    run_id: run,
                    cycle: 1,
                    kind,
                    key: payload.to_string(),
                    payload,
                },
            )
            .await
            .unwrap_or_else(|e| panic!("{}", e.message));
            let id = task.id;
            worker.execute_task(task).await.unwrap();
            store::tasks::get(&st, id).await.unwrap().unwrap()
        };

        for status in [FindingStatus::Rejected, FindingStatus::Fixed, FindingStatus::Duplicate, FindingStatus::Confirmed] {
            let f: Finding = serde_json::from_value(json!({
                "id": FindingId::new(), "project_id": project, "run_id": run, "title": "t", "description": "d",
                "severity": "low", "status": status, "source": "actor", "repro": [], "evidence": [], "claim_ids": [],
                "created_at": chrono::Utc::now(), "updated_at": chrono::Utc::now(),
            }))
            .unwrap();
            store::findings::upsert(&st, &f).await.unwrap();
            let row = execute(TaskKind::ReproduceFinding, json!({"finding_id": f.id})).await;
            assert_eq!(row.state, "canceled", "{status:?}");
            assert!(row.status_message.unwrap()["reason"].as_str().unwrap().contains(status.as_str()));
        }

        let claim = |text: &str| Claim::new(project, text, ClaimSource::Operator { note: String::new() }, None, vec![]);
        let mut retired = claim("retired");
        retired.stale = true;
        let mut tested = claim("tested");
        tested.verdict = ClaimVerdict::Verified;
        for c in [&retired, &tested] {
            store::claims::upsert(&st, c).await.unwrap();
        }
        let scenarios = json!([{"claim_id": retired.id}, {"claim_id": tested.id}]);
        assert_eq!(execute(TaskKind::VerifyClaims, json!({"scenarios": scenarios})).await.state, "canceled");
        assert_eq!(execute(TaskKind::ComposeJourney, json!({"claim_ids": [retired.id]})).await.state, "canceled");

        // One open scenario keeps its task, without the settled ones.
        let open = claim("open");
        store::claims::upsert(&st, &open).await.unwrap();
        let mut payload = json!({"scenarios": [{"claim_id": retired.id}, {"claim_id": open.id}]});
        assert_eq!(drop_settled_work(&st, &TaskKind::VerifyClaims, &mut payload).await.unwrap(), None);
        assert_eq!(payload["scenarios"], json!([{"claim_id": open.id}]));
    }
}
