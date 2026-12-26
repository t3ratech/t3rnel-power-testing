//! Step-by-step journey executor: waits, barriers, assertions, guaranteed cleanup.

use anyhow::Result;
use async_trait::async_trait;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use t3rnel_power_testing_core::*;
use t3rnel_power_testing_gateway::{GatewayDriverHandle, GatewayHttpClient, RequestSpec};
use tracing::debug;

#[async_trait]
pub trait ActorRunner: Send + Sync {
    async fn drive_ui(
        &self,
        surface: SurfaceId,
        persona: Option<&str>,
        goal: &str,
        max_steps: Option<u32>,
        context_id: ContextId,
    ) -> Result<DriveResult, String>;
}

#[async_trait]
pub trait CheckRunner: Send + Sync {
    async fn run_checks(
        &self,
        ids: &[CheckId],
        observation: Option<&ObservationId>,
    ) -> Result<Vec<CheckOutcome>, String>;
}

#[derive(Debug, Clone)]
pub struct CheckOutcome {
    pub check_id: CheckId,
    pub passed: bool,
    pub detail: String,
    pub severity_if_fail: Option<Severity>,
}

#[async_trait]
pub trait WitnessRunner: Send + Sync {
    async fn db_assert(&self, probe: &str, assertion: &Value) -> Result<bool, String>;
    async fn log_assert(&self, probe: &str, pattern: &str, expect_count: Option<u32>) -> Result<bool, String>;
    async fn event_assert(&self, run_id: RunId, kind: &str, min_count: Option<u32>) -> Result<bool, String>;
    async fn mail_assert(&self, persona: &str, subject: Option<&str>, link: Option<&str>) -> Result<bool, String>;
    async fn witness_assert(&self, probe: &str, assertion: &Value, timeout_ms: u64) -> Result<bool, String>;
}

pub struct ExecutorDeps {
    pub http: GatewayHttpClient,
    pub env: EnvironmentTag,
    pub base_url: Option<String>,
    pub drivers: Arc<tokio::sync::RwLock<HashMap<SurfaceId, Arc<GatewayDriverHandle>>>>,
    pub actor: Option<Arc<dyn ActorRunner>>,
    pub checks: Option<Arc<dyn CheckRunner>>,
    pub witness: Option<Arc<dyn WitnessRunner>>,
    pub journey_lookup: Option<Arc<dyn JourneyLookup>>,
}

#[async_trait]
pub trait JourneyLookup: Send + Sync {
    async fn get(&self, name: &str) -> Result<Journey, String>;
}

pub struct RunCtx {
    pub run_id: RunId,
    pub context_id: ContextId,
    pub cycle: u32,
    step_barriers: Arc<tokio::sync::Mutex<HashMap<String, tokio::sync::watch::Receiver<bool>>>>,
    barrier_senders: Arc<tokio::sync::Mutex<HashMap<String, tokio::sync::watch::Sender<bool>>>>,
    pub step_results: Arc<tokio::sync::Mutex<HashMap<String, String>>>,
}

impl RunCtx {
    pub fn new(run_id: RunId, context_id: ContextId, cycle: u32) -> Self {
        Self {
            run_id,
            context_id,
            cycle,
            step_barriers: Default::default(),
            barrier_senders: Default::default(),
            step_results: Default::default(),
        }
    }

    pub async fn register_barrier(&self, step_id: &str) {
        let mut senders = self.barrier_senders.lock().await;
        if senders.contains_key(step_id) {
            return;
        }
        let (tx, rx) = tokio::sync::watch::channel(false);
        senders.insert(step_id.to_string(), tx);
        self.step_barriers.lock().await.insert(step_id.to_string(), rx);
    }

    pub async fn complete_step(&self, step_id: &str, detail: String) {
        self.step_results.lock().await.insert(step_id.to_string(), detail);
        if let Some(tx) = self.barrier_senders.lock().await.get(step_id) {
            let _ = tx.send(true);
        }
    }

    pub async fn await_step(&self, step_id: &str, timeout: Duration) -> bool {
        self.register_barrier(step_id).await;
        let rx = self.step_barriers.lock().await.get(step_id).cloned();
        match rx {
            Some(mut rx) => {
                if *rx.borrow() {
                    return true;
                }
                let deadline = Instant::now() + timeout;
                loop {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return false;
                    }
                    match tokio::time::timeout(remaining, rx.changed()).await {
                        Ok(Ok(())) => {
                            if *rx.borrow() {
                                return true;
                            }
                        }
                        _ => return *rx.borrow(),
                    }
                }
            }
            None => false,
        }
    }
}

#[derive(Debug)]
pub struct JourneyResult {
    pub journey_id: JourneyId,
    pub verified: bool,
    pub trace: VerifiedTrace,
    pub failure: Option<String>,
}

/// Execute a journey (`repeat` times when `repeat > 1`). Cleanup steps always run per iteration.
pub async fn execute(journey: &Journey, deps: &ExecutorDeps, ctx: &RunCtx) -> Result<JourneyResult> {
    let mut trace = VerifiedTrace {
        journey_id: Some(journey.id),
        run_id: ctx.run_id,
        context_id: ctx.context_id,
        steps: vec![],
        observations: vec![],
        seq_range: (0, 0),
        verified: true,
        failure: None,
    };

    let iterations = journey.repeat.max(1);
    let mut failure: Option<String> = None;

    for iter in 0..iterations {
        for step in &journey.steps {
            let started = Instant::now();
            let outcome = run_step(step, deps, ctx).await;
            let dur = started.elapsed().as_millis() as u64;
            let step_label = if iterations > 1 {
                format!("{}#{}", step.id, iter + 1)
            } else {
                step.id.clone()
            };
            match outcome {
                Ok(rec) => {
                    let detail_for_ctx = rec.detail.clone().unwrap_or_default();
                    if let Err(layer_err) = verify_assert_layers(step, deps, ctx, rec.observation_id.as_ref()).await {
                        trace.verified = false;
                        trace.failure = Some(format!("step {} layer assertion: {}", step_label, layer_err));
                        trace.steps.push(TraceStep {
                            step_id: step_label.clone(),
                            hop: hop_name(&step.hop),
                            ok: false,
                            observation_id: rec.observation_id,
                            detail: Some(layer_err.clone()),
                            duration_ms: dur,
                        });
                        failure = Some(format!("step {} failed: {}", step_label, layer_err));
                        break;
                    }

                    trace.steps.push(TraceStep {
                        step_id: step_label,
                        hop: hop_name(&step.hop),
                        ok: true,
                        observation_id: rec.observation_id,
                        detail: rec.detail,
                        duration_ms: dur,
                    });
                    if let Some(obs) = rec.observation_id {
                        trace.observations.push(obs);
                    }
                    ctx.complete_step(&step.id, detail_for_ctx).await;
                }
                Err(e) => {
                    trace.verified = false;
                    trace.failure = Some(format!("step {}: {}", step_label, e));
                    trace.steps.push(TraceStep {
                        step_id: step_label.clone(),
                        hop: hop_name(&step.hop),
                        ok: false,
                        observation_id: None,
                        detail: Some(e.clone()),
                        duration_ms: dur,
                    });
                    failure = Some(format!("step {} failed: {}", step_label, e));
                    break;
                }
            }
        }

        for step in &journey.cleanup {
            let started = Instant::now();
            let res = run_step(step, deps, ctx).await;
            let dur = started.elapsed().as_millis() as u64;
            trace.steps.push(TraceStep {
                step_id: format!("cleanup:{}", step.id),
                hop: hop_name(&step.hop),
                ok: res.is_ok(),
                observation_id: res.as_ref().ok().and_then(|r| r.observation_id),
                detail: match &res {
                    Ok(r) => r.detail.clone(),
                    Err(e) => Some(e.clone()),
                },
                duration_ms: dur,
            });
        }

        if failure.is_some() {
            break;
        }
    }

    Ok(JourneyResult {
        journey_id: journey.id,
        verified: failure.is_none(),
        trace,
        failure,
    })
}

async fn verify_assert_layers(
    step: &JourneyStep,
    deps: &ExecutorDeps,
    ctx: &RunCtx,
    obs_id: Option<&ObservationId>,
) -> Result<(), String> {
    if step.assert_layers.is_empty() {
        return Ok(());
    }
    for layer in &step.assert_layers {
        match layer {
            AssertLayer::Events => {
                if let Some(w) = &deps.witness {
                    let ok = w.event_assert(ctx.run_id, "state_changed", Some(0)).await?;
                    if !ok {
                        return Err("events layer assertion failed".into());
                    }
                }
            }
            AssertLayer::Ui => {
                if let Some(runner) = &deps.checks {
                    let res = runner
                        .run_checks(&[CheckId::new("NET-001"), CheckId::new("NET-002")], obs_id)
                        .await?;
                    if let Some(fail) = res.into_iter().find(|o| !o.passed) {
                        return Err(format!(
                            "UI layer check {} failed: {}",
                            fail.check_id.0, fail.detail
                        ));
                    }
                }
            }
            AssertLayer::Api => {
                if let Some(res) = ctx.step_results.lock().await.get(&step.id) {
                    if res.contains("status=5") || res.contains("status=4") {
                        return Err(format!("API layer error status on step {}: {}", step.id, res));
                    }
                }
            }
            AssertLayer::Db => {
                if let HopKind::DbAssert { probe, assertion } = &step.hop {
                    if let Some(w) = &deps.witness {
                        let ok = w.db_assert(probe, assertion).await?;
                        if !ok {
                            return Err(format!("DB layer assertion failed on probe '{probe}'"));
                        }
                    }
                }
            }
            AssertLayer::Logs => {
                if let HopKind::LogAssert {
                    probe,
                    pattern,
                    expect_count,
                } = &step.hop
                {
                    if let Some(w) = &deps.witness {
                        let ok = w.log_assert(probe, pattern, *expect_count).await?;
                        if !ok {
                            return Err(format!("Logs layer assertion failed on probe '{probe}'"));
                        }
                    }
                }
            }
            AssertLayer::Persistence => {
                if let HopKind::Ui { surface, .. } = &step.hop {
                    if let Some(drv) = deps.drivers.read().await.get(surface).cloned() {
                        let snap = drv
                            .snapshot(AgentRole::Witness)
                            .await
                            .map_err(|e| format!("persistence snapshot failed: {e}"))?;
                        if snap.url.is_empty() && snap.elements.is_empty() && snap.text_digest.is_empty()
                        {
                            return Err("persistence layer failed: surface became empty".into());
                        }
                    }
                }
            }
            AssertLayer::Comms => {
                if let HopKind::MailAssert {
                    persona,
                    subject_contains,
                    link_contains,
                } = &step.hop
                {
                    if let Some(w) = &deps.witness {
                        let ok = w
                            .mail_assert(persona, subject_contains.as_deref(), link_contains.as_deref())
                            .await?;
                        if !ok {
                            return Err(format!("comms layer assertion failed for persona '{persona}'"));
                        }
                    }
                }
            }
            AssertLayer::SiblingSurface | AssertLayer::Sibling | AssertLayer::Fanout => {
                let results = ctx.step_results.lock().await;
                if results.is_empty() {
                    return Err("multi-surface sibling/fanout layer has no recorded step state".into());
                }
            }
        }
    }
    Ok(())
}

struct StepRecord {
    observation_id: Option<ObservationId>,
    detail: Option<String>,
}

async fn run_step(step: &JourneyStep, deps: &ExecutorDeps, ctx: &RunCtx) -> Result<StepRecord, String> {
    match &step.hop {
        HopKind::Ui {
            surface,
            persona,
            goal,
            max_steps,
        } => {
            let actor = deps.actor.as_ref().ok_or("no actor runner configured")?;
            let res = actor
                .drive_ui(*surface, persona.as_deref(), goal, *max_steps, ctx.context_id)
                .await?;
            if !res.goal_achieved {
                return Err(format!("UI goal '{}' not achieved", goal));
            }
            Ok(StepRecord {
                observation_id: res.final_observation,
                detail: Some("goal_achieved=true".into()),
            })
        }
        HopKind::Api {
            method,
            path,
            body,
            persona,
            headers,
        } => {
            let url = resolve_url(path, deps.base_url.as_deref())?;
            let class = if matches!(method.to_ascii_uppercase().as_str(), "GET" | "HEAD" | "OPTIONS") {
                ActionClass::Read
            } else {
                ActionClass::Write
            };
            let mut spec = RequestSpec {
                method: method.clone(),
                url,
                headers: headers.clone(),
                body: body.as_ref().map(|b| serde_json::to_vec(b).unwrap_or_default()),
                persona: persona.clone(),
                timeout_ms: None,
                follow_redirects: true,
            };
            spec.headers
                .entry("content-type".into())
                .or_insert_with(|| "application/json".into());
            let resp = deps
                .http
                .send(AgentRole::Actor, ctx.run_id, deps.env, class, spec, &[])
                .await
                .map_err(|e| e.to_string())?;
            if resp.status >= 500 {
                return Err(format!("server error status={}", resp.status));
            }
            Ok(StepRecord {
                observation_id: None,
                detail: Some(format!("status={}", resp.status)),
            })
        }
        HopKind::DbAssert { probe, assertion } => {
            let w = deps.witness.as_ref().ok_or("no witness configured")?;
            let ok = w.db_assert(probe, assertion).await?;
            if ok {
                Ok(StepRecord {
                    observation_id: None,
                    detail: Some("db_assert=true".into()),
                })
            } else {
                Err("db assertion failed".into())
            }
        }
        HopKind::LogAssert {
            probe,
            pattern,
            expect_count,
        } => {
            let w = deps.witness.as_ref().ok_or("no witness configured")?;
            let ok = w.log_assert(probe, pattern, *expect_count).await?;
            if ok {
                Ok(StepRecord {
                    observation_id: None,
                    detail: Some("log_assert=true".into()),
                })
            } else {
                Err("log assertion failed".into())
            }
        }
        HopKind::EventAssert { event_kind, min_count } => {
            let w = deps.witness.as_ref().ok_or("no witness configured")?;
            let ok = w.event_assert(ctx.run_id, event_kind, *min_count).await?;
            if ok {
                Ok(StepRecord {
                    observation_id: None,
                    detail: Some("event_assert=true".into()),
                })
            } else {
                Err("event assertion failed".into())
            }
        }
        HopKind::MailAssert {
            persona,
            subject_contains,
            link_contains,
        } => {
            let w = deps.witness.as_ref().ok_or("no witness configured")?;
            let ok = w
                .mail_assert(persona, subject_contains.as_deref(), link_contains.as_deref())
                .await?;
            if ok {
                Ok(StepRecord {
                    observation_id: None,
                    detail: Some("mail_assert=true".into()),
                })
            } else {
                Err("mail assertion failed".into())
            }
        }
        HopKind::Wait { condition } => {
            wait_for(condition, deps, ctx).await?;
            Ok(StepRecord {
                observation_id: None,
                detail: Some("wait satisfied".into()),
            })
        }
        HopKind::Check { check_ids } => {
            let runner = deps.checks.as_ref().ok_or("no check runner configured")?;
            let outcomes = runner.run_checks(check_ids, None).await?;
            let failed: Vec<_> = outcomes.iter().filter(|o| !o.passed).collect();
            if failed.is_empty() {
                Ok(StepRecord {
                    observation_id: None,
                    detail: Some(format!("{}/{} checks passed", outcomes.len(), outcomes.len())),
                })
            } else {
                Err(format!(
                    "{} checks failed ({})",
                    failed.len(),
                    failed.iter().map(|f| f.check_id.0.as_str()).collect::<Vec<_>>().join(", ")
                ))
            }
        }
        HopKind::Fork { journeys } => {
            let lookup = deps.journey_lookup.as_ref().ok_or("no journey lookup for fork")?;
            let mut futs = Vec::new();
            for name in journeys {
                let j = lookup.get(name).await?;
                let deps2 = ExecutorDeps {
                    http: deps.http.clone(),
                    env: deps.env,
                    base_url: deps.base_url.clone(),
                    drivers: deps.drivers.clone(),
                    actor: deps.actor.clone(),
                    checks: deps.checks.clone(),
                    witness: deps.witness.clone(),
                    journey_lookup: deps.journey_lookup.clone(),
                };
                let ctx2 = RunCtx {
                    run_id: ctx.run_id,
                    context_id: ContextId::new(),
                    cycle: ctx.cycle,
                    step_barriers: Default::default(),
                    barrier_senders: Default::default(),
                    step_results: ctx.step_results.clone(),
                };
                futs.push(async move { execute(&j, &deps2, &ctx2).await });
            }
            for r in futures::future::join_all(futs).await {
                let r = r.map_err(|e| e.to_string())?;
                if !r.verified {
                    return Err(format!("forked journey {} failed: {:?}", r.journey_id, r.failure));
                }
            }
            Ok(StepRecord {
                observation_id: None,
                detail: Some(format!("{} forked journeys ok", journeys.len())),
            })
        }
        HopKind::Cleanup { action } => {
            debug!("cleanup action: {}", action);
            let parts: Vec<&str> = action.split_whitespace().collect();
            if parts.len() >= 2 && matches!(parts[0].to_uppercase().as_str(), "DELETE" | "POST" | "PUT" | "PATCH") {
                let url = resolve_url(parts[1], deps.base_url.as_deref())?;
                let resp = deps
                    .http
                    .send(
                        AgentRole::Actor,
                        ctx.run_id,
                        deps.env,
                        ActionClass::Write,
                        RequestSpec {
                            method: parts[0].to_uppercase(),
                            url,
                            headers: Default::default(),
                            body: None,
                            persona: None,
                            timeout_ms: Some(10_000),
                            follow_redirects: true,
                        },
                        &[],
                    )
                    .await
                    .map_err(|e| e.to_string())?;
                return Ok(StepRecord {
                    observation_id: None,
                    detail: Some(format!("cleanup {} -> status={}", action, resp.status)),
                });
            }
            Ok(StepRecord {
                observation_id: None,
                detail: Some(format!("cleanup: {}", action)),
            })
        }
    }
}

async fn wait_for(condition: &WaitCondition, deps: &ExecutorDeps, ctx: &RunCtx) -> Result<(), String> {
    match condition {
        WaitCondition::Step { step_id } => {
            let deadline = Duration::from_secs(300);
            if ctx.await_step(step_id, deadline).await {
                Ok(())
            } else {
                Err(format!("timeout waiting for step {}", step_id))
            }
        }
        WaitCondition::Element { description, timeout_ms } => {
            let deadline = Instant::now() + Duration::from_millis(*timeout_ms);
            loop {
                let drivers = deps.drivers.read().await;
                for (_sid, drv) in drivers.iter() {
                    if let Ok(snap) = drv.snapshot(AgentRole::Actor).await {
                        if snap.text_digest.contains(description.as_str())
                            || snap.elements.iter().any(|e| e.name.contains(description.as_str()))
                        {
                            return Ok(());
                        }
                    }
                }
                drop(drivers);
                if Instant::now() >= deadline {
                    return Err(format!("timeout waiting for element '{}'", description));
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }
        WaitCondition::Event { kind, timeout_ms } => {
            let w = deps.witness.as_ref().ok_or("no witness for event wait")?;
            let deadline = Instant::now() + Duration::from_millis(*timeout_ms);
            loop {
                if w.event_assert(ctx.run_id, kind.as_str(), Some(1)).await? {
                    return Ok(());
                }
                if Instant::now() >= deadline {
                    return Err(format!("event {:?} not observed within {}ms", kind, timeout_ms));
                }
                tokio::time::sleep(Duration::from_millis(400)).await;
            }
        }
        WaitCondition::Witness {
            probe,
            assertion,
            timeout_ms,
        } => {
            let w = deps.witness.as_ref().ok_or("no witness")?;
            let ok = w.witness_assert(probe, assertion, *timeout_ms).await?;
            if ok {
                Ok(())
            } else {
                Err(format!("witness probe '{}' assertion failed", probe))
            }
        }
        WaitCondition::Duration { ms } => {
            tokio::time::sleep(Duration::from_millis(*ms)).await;
            Ok(())
        }
    }
}

fn hop_name(h: &HopKind) -> String {
    match h {
        HopKind::Ui { .. } => "ui".into(),
        HopKind::Api { .. } => "api".into(),
        HopKind::DbAssert { .. } => "db_assert".into(),
        HopKind::LogAssert { .. } => "log_assert".into(),
        HopKind::EventAssert { .. } => "event_assert".into(),
        HopKind::MailAssert { .. } => "mail_assert".into(),
        HopKind::Wait { .. } => "wait".into(),
        HopKind::Check { .. } => "check".into(),
        HopKind::Fork { .. } => "fork".into(),
        HopKind::Cleanup { .. } => "cleanup".into(),
    }
}

fn resolve_url(path: &str, base_url: Option<&str>) -> Result<String, String> {
    if path.starts_with("http://") || path.starts_with("https://") {
        return Ok(path.to_string());
    }
    let base = base_url
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("relative API path '{}' requires surface base URL", path))?;
    Ok(format!(
        "{}/{}",
        base.trim_end_matches('/'),
        path.trim_start_matches('/')
    ))
}

#[cfg(test)]
mod executor_layer_tests {
    use super::*;
    use std::sync::Arc;
    use t3rnel_power_testing_gateway::{CompiledPolicy, EnvBroker, Gateway};

    fn test_deps() -> ExecutorDeps {
        let policy = CompiledPolicy::compile(Default::default());
        let gw = Arc::new(Gateway::new(policy, Arc::new(EnvBroker::new())));
        ExecutorDeps {
            http: GatewayHttpClient::new(gw, EnvironmentTag::Local),
            env: EnvironmentTag::Local,
            base_url: None,
            drivers: Default::default(),
            actor: None,
            checks: None,
            witness: None,
            journey_lookup: None,
        }
    }

    #[tokio::test]
    async fn sibling_and_api_assert_layers_enforce_recorded_results() {
        let deps = test_deps();
        let ctx = RunCtx::new(RunId::new(), ContextId::new(), 1);
        let step_err = JourneyStep {
            id: "s1".into(),
            hop: HopKind::Wait {
                condition: WaitCondition::Duration { ms: 1 },
            },
            assert_layers: vec![AssertLayer::Sibling],
            note: None,
        };
        assert!(verify_assert_layers(&step_err, &deps, &ctx, None).await.is_err());

        ctx.complete_step("s1", "status=500".into()).await;
        let step_api_err = JourneyStep {
            assert_layers: vec![AssertLayer::Api],
            ..step_err.clone()
        };
        assert!(verify_assert_layers(&step_api_err, &deps, &ctx, None)
            .await
            .is_err());

        ctx.complete_step("s1", "status=200".into()).await;
        assert!(verify_assert_layers(&step_api_err, &deps, &ctx, None)
            .await
            .is_ok());
    }
}
