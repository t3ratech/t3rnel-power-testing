//! Run loop: preflight, cycles, task honesty checks, saturation, and gate evaluation.

use crate::squad::{self, PlanInput};
use anyhow::Result;
use serde_json::json;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use t3rnel_power_testing_a2a::A2aState;
use t3rnel_power_testing_bus::Bus;
use t3rnel_power_testing_core::*;
use t3rnel_power_testing_scoring::{self, GateThresholds};
use t3rnel_power_testing_store::{self as store, Store};
use tracing::{info, warn};

pub struct RunDeps {
    pub store: Store,
    pub bus: Bus,
    pub a2a: Arc<A2aState>,
    pub gate: GateThresholds,
    pub max_cycles: u32,
    pub cycle_pause_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CycleHealth {
    pub total: usize,
    pub completed: usize,
    pub failed: usize,
    pub still_open: usize,
    /// Tasks recorded as completed that were cut off by their iteration or budget cap:
    /// they did not finish their own work, so they are not counted as completed.
    pub cut_off: usize,
    pub critical_failed: usize,
    pub all_failed: bool,
    pub error_samples: Vec<String>,
}

/// A completed task whose agent loop ran out of iterations or budget (the honest
/// `stopped` field the executor records) rather than calling `finish`.
fn was_cut_off(t: &store::tasks::TaskRow) -> bool {
    matches!(
        t.status_message
            .as_ref()
            .and_then(|m| m.get("stopped"))
            .and_then(|v| v.as_str()),
        Some("max_iterations" | "budget_exceeded")
    )
}

/// Evaluates honest execution outcome for all tasks scheduled in one cycle.
pub fn assess_cycle_honesty(tasks: &[store::tasks::TaskRow], drained_cleanly: bool) -> CycleHealth {
    let mut completed = 0usize;
    let mut failed = 0usize;
    let mut still_open = 0usize;
    let mut cut_off = 0usize;
    let mut critical_failed = 0usize;
    let mut error_samples = Vec::new();

    for t in tasks {
        match t.state.as_str() {
            "completed" if was_cut_off(t) => cut_off += 1,
            "completed" => completed += 1,
            "failed" | "rejected" => {
                failed += 1;
                if matches!(
                    TaskKind::parse(&t.kind),
                    Some(
                        TaskKind::ExploreSurface
                            | TaskKind::DriveJourney
                            | TaskKind::ReproduceFinding
                            | TaskKind::InventoryScenarios
                            | TaskKind::VerifyClaims
                    )
                ) {
                    critical_failed += 1;
                }
                if error_samples.len() < 5 {
                    let msg = t
                        .status_message
                        .as_ref()
                        .and_then(|m| m.get("error").and_then(|v| v.as_str()))
                        .unwrap_or("task failed without error detail");
                    error_samples.push(format!("{} ({}): {}", t.kind, t.id, msg));
                }
            }
            "submitted" | "working" | "input-required" | "auth-required" => {
                still_open += 1;
            }
            _ => {}
        }
    }

    if cut_off > 0 && error_samples.len() < 5 {
        error_samples.push(format!(
            "{cut_off} task(s) stopped at their iteration or budget cap before finishing"
        ));
    }
    if !drained_cleanly && still_open > 0 && error_samples.len() < 5 {
        error_samples.push(format!("{} task(s) did not drain before timeout", still_open));
    }

    let total = tasks.len();
    let all_failed = total > 0 && completed == 0 && (failed > 0 || !drained_cleanly);

    CycleHealth {
        total,
        completed,
        failed,
        still_open,
        cut_off,
        critical_failed,
        all_failed,
        error_samples,
    }
}

pub async fn run_loop(run_id: RunId, project_id: ProjectId, deps: &RunDeps) -> Result<()> {
    run_loop_until(run_id, project_id, deps, None).await
}

/// The cycle a run loop starts at: 1 for a new run, and the cycle that was in
/// progress for a running or paused run whose loop died. Re-planning that cycle is
/// safe because its tasks are inserted under idempotency keys.
pub fn first_cycle(stored_cycle: i32, state: RunState) -> u32 {
    match state {
        RunState::Running | RunState::Paused => stored_cycle.max(1) as u32,
        _ => 1,
    }
}

/// Whether a loop that ended early should leave its run as it is (running or paused)
/// for the next server start to resume: a process shutdown is not an operator stop.
pub fn leave_for_resume(operator_stopped: bool, shutting_down: bool) -> bool {
    shutting_down && !operator_stopped
}

/// Run loops this process is driving, so a resume or a restart sweep never starts a
/// second loop for the same run.
#[derive(Default)]
pub struct ActiveRuns(std::sync::Mutex<std::collections::HashSet<RunId>>);

/// Held while a loop drives a run; releases the run when dropped.
pub struct ActiveRunGuard {
    runs: std::sync::Arc<ActiveRuns>,
    id: RunId,
}

impl ActiveRuns {
    /// Claims `id`, or `None` when a loop in this process already drives it.
    pub fn try_claim(self: &std::sync::Arc<Self>, id: RunId) -> Option<ActiveRunGuard> {
        let mut set = self.0.lock().unwrap_or_else(|e| e.into_inner());
        set.insert(id).then(|| ActiveRunGuard {
            runs: self.clone(),
            id,
        })
    }
}

impl Drop for ActiveRunGuard {
    fn drop(&mut self) {
        self.runs
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.id);
    }
}

pub async fn run_loop_until(
    run_id: RunId,
    project_id: ProjectId,
    deps: &RunDeps,
    mut shutdown: Option<tokio::sync::watch::Receiver<bool>>,
) -> Result<()> {
    let store = &deps.store;

    let row = store::runs::get(store, run_id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("run {run_id} not found"))?;
    let start_cycle = first_cycle(row.cycle, row.state_enum());
    if start_cycle > 1 {
        // The loop that drove this run died (server restart); carry on where it was.
        deps.bus
            .emit(
                run_id,
                start_cycle,
                EventKind::RunResumed,
                AgentRole::Conductor,
                json!({"resumed_at_cycle": start_cycle, "max_cycles": deps.max_cycles}),
            )
            .await?;
    } else {
        store::runs::set_state(store, run_id, RunState::Preflight, Some(0)).await?;
        deps.bus
            .emit(
                run_id,
                0,
                EventKind::RunStarted,
                AgentRole::Conductor,
                json!({"project_id": project_id, "max_cycles": deps.max_cycles}),
            )
            .await?;
        store::runs::set_state(store, run_id, RunState::Mapping, Some(0)).await?;
    }

    let mut cycles_since_new_state = 0u32;
    let mut prev_discovered_states = 0usize;
    let mut prev_findings = 0usize;
    let mut last_cycle = 0u32;
    let mut stopped_early = false;
    let mut run_failed_reason: Option<serde_json::Value> = None;
    let mut total_submitted = 0usize;
    let mut total_completed = 0usize;
    let mut total_failed = 0usize;
    let mut had_critical_failure = false;

    for cycle in start_cycle..=deps.max_cycles.max(1) {
        if shutdown_requested(shutdown.as_ref()) {
            stopped_early = true;
            break;
        }
        if wait_if_paused(store, &deps.bus, run_id, cycle, shutdown.as_mut()).await? {
            stopped_early = true;
            break;
        }

        last_cycle = cycle;
        store::runs::set_state(store, run_id, RunState::Running, Some(cycle)).await?;
        deps.bus
            .emit(run_id, cycle, EventKind::CycleStarted, AgentRole::Conductor, json!({}))
            .await?;

        if cycle == 1 {
            bootstrap_surface_claims_if_empty(store, project_id).await;
        }
        let input = gather_plan_input(store, run_id, project_id, cycle, deps.max_cycles).await?;
        let plan = squad::plan(&input);
        deps.bus
            .emit(
                run_id,
                cycle,
                EventKind::AgentNote,
                AgentRole::Conductor,
                json!({"squad_plan": plan}),
            )
            .await?;

        let submitted = submit_plan(&deps.a2a, run_id, project_id, cycle, &plan).await?;
        total_submitted += submitted;

        let drained_cleanly = wait_cycle_drain(
            store,
            run_id,
            cycle,
            std::time::Duration::from_secs(600),
            shutdown.as_ref(),
        )
        .await?;

        if run_stopped(store, run_id).await? || shutdown_requested(shutdown.as_ref()) {
            stopped_early = true;
            break;
        }

        let cycle_tasks: Vec<store::tasks::TaskRow> = store::tasks::list_for_run(store, run_id, 500)
            .await?
            .into_iter()
            .filter(|t| t.cycle == cycle as i32)
            .collect();
        let health = assess_cycle_honesty(&cycle_tasks, drained_cleanly);
        total_completed += health.completed;
        total_failed += health.failed;
        if health.critical_failed > 0 {
            had_critical_failure = true;
        }

        if health.all_failed {
            warn!(
                "run {} cycle {} failed completely (failed={}, open={}): {:?}",
                run_id, cycle, health.failed, health.still_open, health.error_samples
            );
            run_failed_reason = Some(json!({
                "reason": "cycle_tasks_failed",
                "cycle": cycle,
                "failed": health.failed,
                "still_open": health.still_open,
                "errors": health.error_samples,
            }));
            break;
        }

        let total_states = store::observations::count_discovered_in_run(store, run_id)
            .await
            .unwrap_or(0);
        let new_states = total_states.saturating_sub(prev_discovered_states);
        prev_discovered_states = total_states;
        if new_states > 0 {
            cycles_since_new_state = 0;
        } else {
            cycles_since_new_state += 1;
        }

        let findings = store_findings_this_cycle(store, run_id, cycle).await?;
        let findings_last = prev_findings;
        prev_findings = findings;

        let budget_fraction = estimate_budget_fraction(store, run_id, cycle, deps.max_cycles).await?;
        let verdict = crate::saturate::evaluate(&crate::saturate::SaturationInput {
            new_states_this_cycle: new_states,
            cycles_since_new_state,
            // A surface with no scenario list or an unread document is untested ground, not saturation.
            untested_claims: input.uncovered_claims.len()
                + input.surfaces_without_scenarios.len()
                + input.documents_pending.len(),
            findings_this_cycle: findings,
            findings_last_cycle: findings_last,
            budget_fraction,
            cycles_run: cycle,
            max_cycles: deps.max_cycles,
        });

        deps.bus
            .emit(
                run_id,
                cycle,
                EventKind::CycleCompleted,
                AgentRole::Conductor,
                json!({
                    "new_states": new_states,
                    "findings": findings,
                    "completed_tasks": health.completed,
                    "cut_off_tasks": health.cut_off,
                    "failed_tasks": health.failed,
                    "errors": health.error_samples,
                }),
            )
            .await?;

        // The gate is evaluated after every cycle, not only the last (design §11):
        // the console and reports show readiness moving while the run is still going.
        match t3rnel_power_testing_scoring::evaluate(store, run_id, project_id, cycle, &deps.gate)
            .await
        {
            Ok(gate) => {
                deps.bus
                    .emit(
                        run_id,
                        cycle,
                        EventKind::GateEvaluated,
                        AgentRole::Conductor,
                        json!({
                            "passed": gate.passed,
                            "reasons": gate.reasons,
                            "metrics": gate.metrics,
                            "final": false,
                        }),
                    )
                    .await?;
            }
            Err(e) => tracing::warn!("cycle {} gate evaluation failed: {}", cycle, e),
        }

        if verdict.saturated && (!had_critical_failure || total_completed > 0) {
            info!("run {} saturated at cycle {}: {:?}", run_id, cycle, verdict.reasons);
            deps.bus
                .emit(
                    run_id,
                    cycle,
                    EventKind::SaturationReached,
                    AgentRole::Conductor,
                    json!({"reasons": verdict.reasons}),
                )
                .await?;
            store::runs::set_state(store, run_id, RunState::Saturating, Some(cycle)).await?;
            break;
        }

        tokio::time::sleep(std::time::Duration::from_millis(deps.cycle_pause_ms)).await;
    }

    if let Some(err_payload) = run_failed_reason {
        store::runs::set_state(store, run_id, RunState::Failed, Some(last_cycle)).await?;
        deps.bus
            .emit(
                run_id,
                last_cycle,
                EventKind::RunFailed,
                AgentRole::Conductor,
                err_payload,
            )
            .await?;
        return Ok(());
    }

    if stopped_early {
        let operator_stopped = run_stopped(store, run_id).await.unwrap_or(false);
        if leave_for_resume(operator_stopped, shutdown_requested(shutdown.as_ref())) {
            tracing::info!(
                "run {} interrupted by shutdown in cycle {}; it resumes when the server starts",
                run_id,
                last_cycle
            );
            return Ok(());
        }
        store::runs::set_state(store, run_id, RunState::Stopped, Some(last_cycle)).await?;
        deps.bus
            .emit(
                run_id,
                last_cycle,
                EventKind::RunStopped,
                AgentRole::Conductor,
                json!({"reason": "operator_stop"}),
            )
            .await?;
        return Ok(());
    }

    store::runs::set_state(store, run_id, RunState::Gated, Some(last_cycle)).await?;
    let report =
        t3rnel_power_testing_scoring::evaluate(store, run_id, project_id, last_cycle, &deps.gate)
            .await?;
    let execution_healthy =
        !(had_critical_failure || total_submitted > 0 && total_completed == 0 && total_failed > 0);
    let final_passed = report.passed && execution_healthy;

    let mut reasons = report.reasons.clone();
    if !execution_healthy {
        reasons.push(format!(
            "execution incomplete: {} task(s) failed ({} completed cleanly)",
            total_failed, total_completed
        ));
    }

    deps.bus
        .emit(
            run_id,
            last_cycle,
            EventKind::GateEvaluated,
            AgentRole::Conductor,
            json!({
                "passed": final_passed,
                "reasons": reasons,
                "metrics": report.metrics,
                "final": true
            }),
        )
        .await?;

    let final_state = if final_passed {
        RunState::Stopped
    } else {
        RunState::Failed
    };
    store::runs::set_state(store, run_id, final_state, Some(last_cycle)).await?;
    deps.bus
        .emit(
            run_id,
            last_cycle,
            if final_passed {
                EventKind::RunStopped
            } else {
                EventKind::RunFailed
            },
            AgentRole::Conductor,
            json!({
                "gate": final_passed,
                "reasons": reasons,
                "completed_tasks": total_completed,
                "failed_tasks": total_failed,
            }),
        )
        .await?;
    Ok(())
}

fn shutdown_requested(rx: Option<&tokio::sync::watch::Receiver<bool>>) -> bool {
    rx.is_some_and(|r| *r.borrow())
}

async fn wait_if_paused(
    store: &Store,
    bus: &Bus,
    run_id: RunId,
    cycle: u32,
    shutdown: Option<&mut tokio::sync::watch::Receiver<bool>>,
) -> Result<bool> {
    if run_paused(store, run_id).await? {
        store::runs::set_state(store, run_id, RunState::Paused, Some(cycle)).await?;
        bus.emit(run_id, cycle, EventKind::RunPaused, AgentRole::Conductor, json!({}))
            .await?;
        while run_paused(store, run_id).await? {
            if run_stopped(store, run_id).await?
                || shutdown.as_deref().is_some_and(|r| *r.borrow())
            {
                return Ok(true);
            }
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
        if !run_stopped(store, run_id).await? {
            store::runs::set_state(store, run_id, RunState::Running, Some(cycle)).await?;
            bus.emit(
                run_id,
                cycle,
                EventKind::RunResumed,
                AgentRole::Conductor,
                json!({}),
            )
            .await?;
        }
    }
    run_stopped(store, run_id).await
}

async fn run_paused(store: &Store, run_id: RunId) -> Result<bool> {
    let row = store::runs::get(store, run_id).await?;
    Ok(row.map(|r| r.state_enum() == RunState::Paused).unwrap_or(false))
}

async fn run_stopped(store: &Store, run_id: RunId) -> Result<bool> {
    let row = store::runs::get(store, run_id).await?;
    Ok(row
        .map(|r| matches!(r.state_enum(), RunState::Stopped | RunState::Failed))
        .unwrap_or(true))
}

async fn bootstrap_surface_claims_if_empty(store: &Store, project_id: ProjectId) {
    let existing = match store::claims::for_project(store, project_id, None).await {
        Ok(c) => c,
        Err(_) => return,
    };
    if !existing.is_empty() {
        return;
    }
    let surfaces = match store::misc::surfaces_for_project(store, project_id).await {
        Ok(s) => s,
        Err(_) => return,
    };
    for s in surfaces {
        let label = s.base.as_deref().unwrap_or(&s.name);
        let text = format!(
            "Surface '{}' ({}) renders primary workflows without errors, blocking defects, or accessibility regressions.",
            s.name, label
        );
        let claim = Claim::new(
            project_id,
            text,
            ClaimSource::Operator {
                note: format!("auto-bootstrap surface {}", s.name),
            },
            Some("surface".into()),
            vec![s.id],
        );
        if let Err(e) = store::claims::upsert(store, &claim).await {
            warn!("failed bootstrapping baseline claim for surface {}: {}", s.id, e);
        }
    }
}

async fn gather_plan_input(
    store: &Store,
    run_id: RunId,
    project_id: ProjectId,
    cycle: u32,
    max_cycles: u32,
) -> Result<PlanInput> {
    let mut input = PlanInput {
        cycle,
        mine_lessons: cycle.is_multiple_of(5) || cycle == max_cycles.max(1),
        compute_report: cycle >= max_cycles.max(1) || cycle > 1,
        ..Default::default()
    };

    input.personas = store::misc::personas_for_project(store, project_id).await?;

    let claims: Vec<Claim> =
        store::claims::for_project(store, project_id, Some(ClaimVerdict::NotYetTested))
            .await?;
    input.uncovered_claims = claims.iter().map(|c| c.id).collect();
    input.untested_scenarios = claims
        .into_iter()
        .map(|c| squad::Scenario {
            id: c.id,
            surface: c.surfaces.first().copied(),
            text: c.text,
            module: c.module,
        })
        .collect();

    let violated =
        store::claims::for_project(store, project_id, Some(ClaimVerdict::Violated)).await?;
    input.violated_claims = violated.iter().map(|c| c.id).collect();

    let cands =
        store::findings::for_project(store, project_id, Some(FindingStatus::Candidate)).await?;
    input.candidate_findings = cands.iter().map(|f| squad::Candidate { id: f.id, surface: f.surface }).collect();

    // The Judge records a reproduced finding as `Reproduced`; that is the design's
    // "confirmed" step, so both feed test authoring (nothing else ever set Confirmed,
    // and the Scribe never ran).
    let mut confirmed =
        store::findings::for_project(store, project_id, Some(FindingStatus::Confirmed)).await?;
    confirmed.extend(
        store::findings::for_project(store, project_id, Some(FindingStatus::Reproduced)).await?,
    );
    input.confirmed_findings = confirmed.iter().map(|f| f.id).collect();

    let uninspected = store::observations::uninspected_states(store, run_id).await?;
    let mut by_surface: BTreeMap<String, usize> = Default::default();
    for s in &uninspected {
        if let Some(sid) = s.get("surface_id").and_then(|v| v.as_str()) {
            *by_surface.entry(sid.to_string()).or_default() += 1;
        }
    }
    input.new_states_by_surface = by_surface
        .into_iter()
        .filter_map(|(sid, n)| SurfaceId::parse(&sid).ok().map(|id| (id, n)))
        .collect();

    let surfaces = store::misc::surfaces_for_project(store, project_id).await?;
    let listed = store::claims::listed_surfaces(store, project_id).await?;
    input.surfaces_without_scenarios = surfaces
        .iter()
        .filter(|s| s.env != EnvironmentTag::Production && !listed.contains(&s.id))
        .map(|s| s.id)
        .collect();
    input.configured_surfaces = surfaces;

    input.documents_pending = store::misc::unread_document_parts(store, project_id, run_id).await?;

    let journeys = store::journeys_for_project(store, project_id).await?;
    input.journeys_due = journeys.iter().map(|j| j.id).collect();

    Ok(input)
}

async fn submit_plan(
    a2a: &Arc<A2aState>,
    run_id: RunId,
    project_id: ProjectId,
    cycle: u32,
    plan: &squad::SquadPlan,
) -> Result<usize> {
    let mut ctx_ids: HashMap<String, ContextId> = Default::default();
    for cp in &plan.contexts {
        let ctx = store::contexts::create(&a2a.store, run_id, Some(&cp.label)).await?;
        ctx_ids.insert(cp.label.clone(), ctx);
    }
    if plan.contexts.is_empty() {
        let ctx = store::contexts::create(&a2a.store, run_id, Some("default")).await?;
        ctx_ids.insert("default".into(), ctx);
    }
    let default_ctx = ctx_ids.values().next().copied().unwrap_or_else(ContextId::new);
    let dispatcher = a2a.dispatcher.lock().await.clone();
    let mut submitted = 0usize;

    for ta in &plan.tasks {
        let ctx = ctx_ids.get(&ta.context_label).copied().unwrap_or(default_ctx);
        let agent_id = store::agents::for_role(&a2a.store, ta.role)
            .await?
            .map(|a| a.agent_id)
            .unwrap_or_else(AgentId::new);

        let mut payload = ta.payload.clone();
        if let Some(obj) = payload.as_object_mut() {
            obj.insert("role".into(), json!(ta.role.as_str()));
            obj.insert("context_label".into(), json!(ta.context_label));
            obj.insert("project_id".into(), json!(project_id));
        }

        let scoped_key = format!("c{}-{}", cycle, ta.key);
        // A resumed cycle is planned again; its tasks already exist.
        if store::tasks::find_in_run(&a2a.store, run_id, ta.kind.as_str(), &scoped_key)
            .await?
            .is_some()
        {
            continue;
        }

        let task = t3rnel_power_testing_a2a::tasks::submit(
            &a2a.store,
            &t3rnel_power_testing_a2a::NewTask {
                context_id: ctx,
                agent_id,
                run_id,
                cycle: cycle as i32,
                kind: ta.kind.clone(),
                payload,
                key: scoped_key,
            },
        )
        .await
        .map_err(|e| anyhow::anyhow!("submit task {} failed: {}", ta.key, e.message))?;
        submitted += 1;

        let mut ev = EventEnvelope::new(run_id, cycle, EventKind::TaskSubmitted, ta.role)
            .with_context(ctx)
            .with_payload(json!({
                "task_id": task.id,
                "kind": task.kind,
                "role": ta.role.as_str(),
            }));
        if let Err(e) = a2a.bus.publish(&mut ev).await {
            warn!("failed to publish TaskSubmitted for {}: {}", task.id, e);
        }

        if let Some(d) = &dispatcher {
            let d = Arc::clone(d);
            let state = Arc::clone(a2a);
            let t = task.clone();
            tokio::spawn(async move {
                if let Err(e) = d.dispatch(state, t).await {
                    warn!("conductor task dispatch failed: {}", e);
                }
            });
        }
    }
    Ok(submitted)
}

/// What the drain wait has seen: when anything last moved, and when the queue last got
/// shorter.
struct Drain {
    marker: Option<(i64, Option<chrono::DateTime<chrono::Utc>>)>,
    fewest_open: i64,
    last_progress: std::time::Instant,
    last_fall: std::time::Instant,
    last_look: std::time::Instant,
    idle_reported: bool,
}

impl Drain {
    fn new(now: std::time::Instant) -> Self {
        Self {
            marker: None,
            fewest_open: i64::MAX,
            last_progress: now,
            last_fall: now,
            last_look: now,
            idle_reported: false,
        }
    }

    /// Takes the time since the last look out of the cap when no model answered in it: the
    /// workers wait then, and no task can finish. Called before each `timed_out`.
    fn note_models(&mut self, answering: bool, now: std::time::Instant) {
        if !answering {
            self.last_fall += now.duration_since(self.last_look);
        }
        self.last_look = now;
    }

    /// Takes one look at the queue; true when the wait should give up.
    fn timed_out(
        &mut self,
        open: i64,
        latest: Option<chrono::DateTime<chrono::Utc>>,
        now: std::time::Instant,
        idle: std::time::Duration,
    ) -> bool {
        if self.marker != Some((open, latest)) {
            self.marker = Some((open, latest));
            self.last_progress = now;
            self.idle_reported = false;
        }
        // Time in which nobody works says nothing about the queue, so it does not count.
        let nobody_working = now.duration_since(self.last_progress) > idle;
        if open < self.fewest_open || nobody_working {
            self.fewest_open = self.fewest_open.min(open);
            self.last_fall = now;
        }
        now.duration_since(self.last_fall) > idle * DRAIN_HARD_CAP_FACTOR
    }

    /// True once per quiet spell, when nothing has moved for `idle`. A live worker keeps
    /// touching its task, so this means no worker is running.
    fn newly_idle(&mut self, now: std::time::Instant, idle: std::time::Duration) -> bool {
        let report = !self.idle_reported && now.duration_since(self.last_progress) > idle;
        self.idle_reported |= report;
        report
    }
}

/// Waits for the cycle's tasks to drain. A queue that is worked on without getting shorter is
/// given `DRAIN_HARD_CAP_FACTOR * idle`. A queue that is being worked down is
/// waited for, however long: planning the next cycle on top of it would grow it without
/// limit. Time in which no model answers does not count: the workers wait and go on by
/// themselves. A queue untouched for `idle` is only reported: its workers are down or being
/// restarted, and failing the run, however long they are away, would freeze the queue they
/// are about to come back to. Stopping the run ends the wait.
async fn wait_cycle_drain(
    store: &Store,
    run_id: RunId,
    cycle: u32,
    idle: std::time::Duration,
    shutdown: Option<&tokio::sync::watch::Receiver<bool>>,
) -> Result<bool> {
    let started = std::time::Instant::now();
    let mut drain = Drain::new(started);
    loop {
        if run_stopped(store, run_id).await? || shutdown_requested(shutdown) {
            return Ok(false);
        }
        let (open, latest) = store::tasks::activity_for_run(store, run_id).await?;
        if open == 0 {
            return Ok(true);
        }
        let silent = store::model_outage::current(store)
            .await?
            .is_some_and(|o| o.is_on(chrono::Utc::now()));
        let now = std::time::Instant::now();
        drain.note_models(!silent, now);
        if drain.timed_out(open, latest, now, idle) {
            warn!(
                "cycle {} drain timeout with {} tasks open (idle {:?}, waited {:?})",
                cycle,
                open,
                now - drain.last_progress,
                now - started
            );
            return Ok(false);
        }
        if drain.newly_idle(now, idle) {
            warn!(
                "cycle {} has {} tasks open and none has moved for {:?}: no worker is running; waiting for one",
                cycle, open, idle
            );
        }
        tokio::time::sleep(std::time::Duration::from_millis(750)).await;
    }
}

const DRAIN_HARD_CAP_FACTOR: u32 = 6;

fn _unused_count_states_marker() {}

async fn store_findings_this_cycle(store: &Store, run_id: RunId, cycle: u32) -> Result<usize> {
    let findings = store::findings::for_run(store, run_id).await?;
    Ok(findings.iter().filter(|f| f.cycle == Some(cycle)).count())
}

async fn estimate_budget_fraction(
    _store: &Store,
    _run_id: RunId,
    cycle: u32,
    max_cycles: u32,
) -> Result<f32> {
    if max_cycles == 0 {
        return Ok(1.0);
    }
    Ok((cycle as f32 / max_cycles as f32).clamp(0.0, 1.0))
}

#[cfg(test)]
mod run_honesty_tests {
    use super::*;
    use chrono::Utc;

    fn mk_task(kind: &str, state: &str, err: Option<&str>) -> store::tasks::TaskRow {
        let now = Utc::now();
        store::tasks::TaskRow {
            id: TaskId::new(),
            context_id: ContextId::new(),
            agent_id: AgentId::new(),
            run_id: RunId::new(),
            cycle: 1,
            kind: kind.into(),
            state: state.into(),
            payload: json!({}),
            status_message: err.map(|e| json!({ "error": e })),
            artifacts: json!([]),
            history: json!([]),
            idempotency_key: "k".into(),
            created_at: now,
            updated_at: now,
        }
    }

    #[test]
    fn tasks_cut_off_by_their_cap_are_not_counted_as_completed() {
        let mut capped = mk_task("explore.surface", "completed", None);
        capped.status_message = Some(json!({"stopped": "max_iterations"}));
        let mut broke = mk_task("inspect.state", "completed", None);
        broke.status_message = Some(json!({"stopped": "budget_exceeded"}));
        let mut done = mk_task("inspect.state", "completed", None);
        done.status_message = Some(json!({"stopped": "finished"}));
        let h = assess_cycle_honesty(&[capped, broke, done], true);
        assert_eq!((h.completed, h.cut_off), (1, 2));
        assert!(h.error_samples.iter().any(|e| e.contains("2 task(s) stopped")));
        assert!(!h.all_failed);
    }

    #[test]
    fn all_failed_cycle_marks_all_failed_and_captures_errors() {
        let tasks = vec![
            mk_task("explore_surface", "failed", Some("missing LLM key")),
            mk_task("compose_journey", "failed", Some("missing LLM key")),
        ];
        let health = assess_cycle_honesty(&tasks, true);
        assert!(health.all_failed);
        assert_eq!(health.completed, 0);
        assert_eq!(health.failed, 2);
        assert_eq!(health.critical_failed, 1);
        assert!(health.error_samples[0].contains("missing LLM key"));
    }

    #[test]
    fn mixed_cycle_tracks_partial_critical_failure() {
        let tasks = vec![
            mk_task("inspect_state", "completed", None),
            mk_task("explore_surface", "failed", Some("driver unreachable")),
        ];
        let health = assess_cycle_honesty(&tasks, true);
        assert!(!health.all_failed);
        assert_eq!(health.completed, 1);
        assert_eq!(health.failed, 1);
        assert_eq!(health.critical_failed, 1);
    }

    #[test]
    fn critical_failures_count_for_the_stored_wire_kind_names() {
        let tasks = vec![
            mk_task("explore.surface", "failed", Some("driver unreachable")),
            mk_task("drive.journey", "failed", Some("step 3 timed out")),
            mk_task("fuzz.target", "failed", Some("model error")),
            mk_task("inspect.state", "completed", None),
        ];
        let health = assess_cycle_honesty(&tasks, true);
        assert_eq!(health.failed, 3);
        assert_eq!(health.critical_failed, 2, "explore.surface and drive.journey are critical");
    }

    #[test]
    fn a_worker_outage_is_reported_once_and_does_not_end_the_cycle() {
        use std::time::{Duration, Instant};
        let idle = Duration::from_secs(600);
        let t0 = Instant::now();
        let at = |secs: u64| t0 + Duration::from_secs(secs);
        let stamp = |n: i64| chrono::DateTime::from_timestamp(n, 0);
        let mut drain = Drain::new(t0);

        assert!(!drain.timed_out(91, stamp(1), at(1), idle));
        assert!(!drain.newly_idle(at(599), idle));

        // Workers stopped for 26 minutes: said once, and the cycle keeps waiting.
        assert!(!drain.timed_out(91, stamp(1), at(700), idle));
        assert!(drain.newly_idle(at(700), idle));
        assert!(!drain.timed_out(91, stamp(1), at(1560), idle));
        assert!(!drain.newly_idle(at(1560), idle));

        // They come back, and a later outage is reported again.
        assert!(!drain.timed_out(90, stamp(2), at(1600), idle));
        assert!(!drain.newly_idle(at(1600), idle));
        assert!(drain.newly_idle(at(2300), idle));

        // Away for far longer than the cap: still waited for.
        for minute in 39..400 {
            assert!(!drain.timed_out(90, stamp(2), at(minute * 60), idle), "minute {minute}");
        }

        // Back at work but finishing nothing: the cap counts from their return.
        let back = 400 * 60;
        let gave_up_at = (0..20u64)
            .map(|step| step * 500)
            .find(|s| drain.timed_out(90, stamp(3 + *s as i64), at(back + s), idle));
        assert_eq!(gave_up_at, Some(4000));
    }

    #[test]
    fn only_the_time_in_which_models_answer_counts_against_the_cap() {
        use std::time::{Duration, Instant};
        let idle = Duration::from_secs(600);
        let t0 = Instant::now();
        // Looks once a minute at five open tasks that workers keep touching; returns the minute
        // the wait gives up.
        let gave_up = |answering: fn(u64) -> bool| {
            let mut drain = Drain::new(t0);
            (0..2000u64).find(|&minute| {
                let now = t0 + Duration::from_secs(60 * minute);
                drain.note_models(answering(minute), now);
                drain.timed_out(5, chrono::DateTime::from_timestamp(minute as i64, 0), now, idle)
            })
        };
        assert_eq!(gave_up(|_| true), Some(61), "stuck with models answering");
        assert_eq!(gave_up(|_| false), None, "no model answers");
        // Silent from minute 31 to 930: the cap goes on where it was.
        assert_eq!(gave_up(|m| !(31..=930).contains(&m)), Some(961));
    }

    /// The wait itself, against a database: it outlasts an outage well past the cap, and gives
    /// up on the same stuck task once a model answers.
    #[tokio::test]
    async fn live_a_model_outage_does_not_end_the_cycle() {
        use std::time::Duration;
        let Ok(url) = std::env::var("T3PT_TEST_DATABASE_URL") else {
            return;
        };
        let st = Store::connect(&url).await.unwrap();
        let project =
            store::projects::create(&st, "drain-outage", "live", &store::ProjectConfig::default()).await.unwrap();
        let new_run = store::NewRun {
            project_id: project.id,
            name: "drain".into(),
            max_cycles: 1,
            config: json!({}),
        };
        let run = store::runs::create(&st, &new_run).await.unwrap().id;
        store::runs::set_state(&st, run, RunState::Running, Some(1)).await.unwrap();
        let mut task = mk_task("explore.surface", "working", None);
        task.run_id = run;
        task.idempotency_key = format!("drain-{run}");
        sqlx::query("INSERT INTO contexts (id, run_id, label) VALUES ($1, $2, 'test')")
            .bind(task.context_id)
            .bind(run)
            .execute(st.pool())
            .await
            .unwrap();
        store::tasks::insert_idempotent(&st, &task).await.unwrap();

        // A worker that is alive and finishes nothing.
        let (worker, id) = (st.clone(), task.id);
        let alive = tokio::spawn(async move {
            loop {
                store::tasks::touch_working(&worker, id).await.unwrap();
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        });
        let idle = Duration::from_millis(1000); // the cap is six times this
        store::model_outage::record(&st, "a is rate limited").await.unwrap();
        let mut wait = Box::pin(wait_cycle_drain(&st, run, 1, idle, None));
        let during = tokio::time::timeout(Duration::from_secs(12), &mut wait).await;
        store::model_outage::clear(&st).await.unwrap();
        assert!(during.is_err(), "gave up while no model answered: {during:?}");
        let after = tokio::time::timeout(Duration::from_secs(12), &mut wait).await;
        alive.abort();
        assert!(!after.expect("a stuck task is given up on").unwrap());
    }

    #[test]
    fn a_shrinking_queue_is_waited_for_and_a_churning_one_is_not() {
        use std::time::{Duration, Instant};
        let idle = Duration::from_secs(600);
        let t0 = Instant::now();
        let stamp = |n: i64| chrono::DateTime::from_timestamp(n, 0);

        // Fifty tasks, one finished every 500s: far past six idle windows, still working.
        let mut drain = Drain::new(t0);
        for step in 0..50 {
            let now = t0 + Duration::from_secs(500 * step);
            assert!(!drain.timed_out(50 - step as i64, stamp(step as i64), now, idle), "step {step}");
        }

        // The same activity with nothing ever finishing is given up on.
        let mut drain = Drain::new(t0);
        let gave_up = (0..50).any(|step| {
            drain.timed_out(5, stamp(step), t0 + Duration::from_secs(500 * step as u64), idle)
        });
        assert!(gave_up);
    }

    #[test]
    fn timeout_with_open_tasks_and_zero_completed_flags_all_failed() {
        let tasks = vec![mk_task("explore_surface", "working", None)];
        let health = assess_cycle_honesty(&tasks, false);
        assert!(health.all_failed);
        assert_eq!(health.still_open, 1);
        assert!(!health.error_samples.is_empty());
    }
}

#[cfg(test)]
mod resume_tests {
    use super::*;

    #[test]
    fn a_dead_loop_resumes_at_its_cycle_and_a_new_run_starts_at_one() {
        assert_eq!(first_cycle(4, RunState::Running), 4);
        assert_eq!(first_cycle(3, RunState::Paused), 3);
        assert_eq!(first_cycle(0, RunState::Running), 1);
        assert_eq!(first_cycle(0, RunState::Draft), 1);
        assert_eq!(first_cycle(7, RunState::Draft), 1);
    }

    #[test]
    fn a_shutdown_leaves_the_run_for_resume_and_an_operator_stop_does_not() {
        assert!(leave_for_resume(false, true));
        assert!(!leave_for_resume(true, true));
        assert!(!leave_for_resume(true, false));
        assert!(!leave_for_resume(false, false));
    }

    #[test]
    fn one_loop_per_run_until_the_guard_drops() {
        let runs = std::sync::Arc::new(ActiveRuns::default());
        let id = RunId::new();
        let g = runs.try_claim(id).expect("first claim");
        assert!(runs.try_claim(id).is_none(), "second loop refused");
        assert!(runs.try_claim(RunId::new()).is_some(), "other runs unaffected");
        drop(g);
        assert!(runs.try_claim(id).is_some(), "released when the loop ends");
    }
}
