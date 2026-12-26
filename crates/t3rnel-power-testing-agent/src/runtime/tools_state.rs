//! Findings, claims, inbox, surfaces, personas, journeys, and note tool handlers.

use super::evidence::{objection, Scenario};
use super::{opt_any_str, req_str, RuntimeExecutor, BROWSER_LOST};
use crate::tools::names;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use t3rnel_power_testing_core::*;
use t3rnel_power_testing_host::ports::InboxQuestion;
use t3rnel_power_testing_store::{self as store};

impl RuntimeExecutor {
    pub(crate) async fn try_execute_state(
        &self,
        tool: &str,
        args: &Value,
    ) -> Option<Result<Value, String>> {
        let res = match tool {
            names::NOTE => match req_str(args, "text") {
                Ok(text) => {
                    self.emit(EventKind::AgentNote, json!({"note": text}));
                    Ok(json!({"ok": true}))
                }
                Err(e) => Err(e),
            },
            names::FINISH => match self.unfinished_scenarios().await {
                Some(objection) => Err(objection),
                None => Ok(json!({
                    "finished": true,
                    "summary": args.get("summary").cloned().unwrap_or(Value::Null),
                    "data": args.get("data").cloned().unwrap_or(Value::Null),
                })),
            },
            names::EMIT_FINDING => self.emit_finding(args).await,
            names::GET_FINDING => self.exec_get_finding(args).await,
            names::GET_CLAIMS => self.exec_get_claims(args).await,
            names::GET_FINDINGS => {
                store::findings::for_run(&self.deps.store, self.deps.run_id)
                    .await
                    .map(|findings| json!({"findings": findings}))
                    .map_err(|e| e.to_string())
            }
            names::GET_RUN_SUMMARY => self.exec_get_run_summary().await,
            names::EMIT_CLAIMS => self.exec_emit_claims(args).await,
            names::EMIT_VERDICT => self.exec_emit_verdict(args).await,
            names::EMIT_CLAIM_VERDICT => self.exec_emit_claim_verdict(args).await,
            names::ASK_OPERATOR => self.exec_ask_operator(args).await,
            names::GET_SURFACE_MODEL => self.exec_get_surface_model(args).await,
            names::GET_PERSONAS => store::personas_for_project(&self.deps.store, self.deps.project_id)
                .await
                .map(|personas| json!({"personas": personas}))
                .map_err(|e| e.to_string()),
            names::GET_JOURNEY => self.exec_get_journey(args).await,
            names::EMIT_JOURNEY => self.exec_emit_journey(args).await,
            names::EMIT_REPORT => {
                self.emit(
                    EventKind::AgentNote,
                    json!({"report_requested": true, "args": args}),
                );
                Ok(json!({"ok": true, "note": "report renders at run end via bugzoo"}))
            }
            _ => return None,
        };
        Some(res)
    }

    async fn emit_finding(&self, args: &Value) -> Result<Value, String> {
        if self.browser_lost() {
            return Err(BROWSER_LOST.into());
        }
        let title = req_str(args, "title")?;
        let expected = args.get("expected").and_then(|v| v.as_str()).unwrap_or("").trim();
        let actual = args.get("actual").and_then(|v| v.as_str()).unwrap_or("").trim();
        let repro = string_array(args, "repro");
        if let Some(why) = finding_rejection(&title, expected, actual, &repro) {
            return Err(why);
        }
        let description = args.get("description").and_then(|v| v.as_str()).unwrap_or("");
        let f = Finding {
            id: FindingId::new(),
            project_id: self.deps.project_id,
            run_id: self.deps.run_id,
            cycle: Some(self.deps.cycle),
            title,
            description: format!("{description}\n\nExpected: {expected}\nActual: {actual}"),
            severity: args
                .get("severity")
                .and_then(|v| v.as_str())
                .and_then(Severity::parse)
                .unwrap_or(Severity::Medium),
            status: FindingStatus::Candidate,
            source: self.deps.agent.as_str().to_string(),
            surface: args
                .get("surface_id")
                .and_then(|v| v.as_str())
                .and_then(|s| SurfaceId::parse(s).ok())
                .or(self.default_surface),
            state_fingerprint: args
                .get("state_fingerprint")
                .and_then(|v| v.as_str())
                .map(String::from),
            repro,
            evidence: vec![],
            judge: None,
            flake: None,
            module: args.get("module").and_then(|v| v.as_str()).map(String::from),
            claim_ids: args
                .get("claim_ids")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().and_then(|s| ClaimId::parse(s).ok()))
                        .collect()
                })
                .unwrap_or_default(),
            owner_hint: args
                .get("owner_hint")
                .and_then(|v| v.as_str())
                .map(String::from),
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
        };
        self.record_finding(&f).await
    }

    /// Stores a finding, or adds this sighting to the one it repeats, which keeps its status and text.
    pub(super) async fn record_finding(&self, f: &Finding) -> Result<Value, String> {
        let (store, print) = (&self.deps.store, f.state_fingerprint.as_deref());
        let prev = store::findings::find_duplicate(store, self.deps.project_id, print, &f.title)
            .await
            .map_err(|e| e.to_string())?;
        let (id, is_open_now) = match prev {
            Some(id) => {
                let reopened = store::findings::record_occurrence(store, id, &f.repro, &f.claim_ids)
                    .await
                    .map_err(|e| e.to_string())?;
                (id, reopened)
            }
            None => (store::findings::upsert(store, f).await.map_err(|e| e.to_string())?, true),
        };
        if is_open_now {
            self.emit(
                EventKind::FindingCandidate,
                json!({
                    "finding_id": id,
                    "title": f.title,
                    "severity": f.severity.as_str(),
                    "source": f.source,
                }),
            );
        }
        Ok(match prev {
            Some(_) => json!({"finding_id": id, "deduplicated": true, "reopened": is_open_now}),
            None => json!({"finding_id": id}),
        })
    }

    async fn exec_get_finding(&self, args: &Value) -> Result<Value, String> {
        let fid = opt_any_str(args, &["id", "finding_id"]).ok_or("finding_id required")?;
        let id = FindingId::parse(&fid).map_err(|e| e.to_string())?;
        let f = store::findings::get(&self.deps.store, id)
            .await
            .map_err(|e| e.to_string())?;
        Ok(json!({"finding": f}))
    }

    async fn exec_get_claims(&self, args: &Value) -> Result<Value, String> {
        let verdict = args
            .get("verdict")
            .and_then(|v| v.as_str())
            .and_then(ClaimVerdict::parse);
        let claims = store::claims::for_project(&self.deps.store, self.deps.project_id, verdict)
            .await
            .map_err(|e| e.to_string())?;
        let surface = opt_any_str(args, &["surface_id"]).and_then(|s| SurfaceId::parse(&s).ok());
        let number = |key: &str, default: u64| args.get(key).and_then(|v| v.as_u64()).unwrap_or(default) as usize;
        Ok(claim_page(claims, surface, number("offset", 0), number("limit", 40)))
    }

    async fn exec_get_run_summary(&self) -> Result<Value, String> {
        let run = store::runs::get(&self.deps.store, self.deps.run_id)
            .await
            .map_err(|e| e.to_string())?;
        let findings = store::findings::for_run(&self.deps.store, self.deps.run_id)
            .await
            .map_err(|e| e.to_string())?;
        let claims = store::claims::for_project(&self.deps.store, self.deps.project_id, None)
            .await
            .map_err(|e| e.to_string())?;
        Ok(json!({
            "run": run,
            "findings_count": findings.len(),
            "claims": {
                "total": claims.len(),
                "verified": claims.iter().filter(|c| c.verdict == ClaimVerdict::Verified).count(),
                "violated": claims.iter().filter(|c| c.verdict == ClaimVerdict::Violated).count(),
                "not_yet_tested": claims.iter().filter(|c| c.verdict == ClaimVerdict::NotYetTested).count(),
            }
        }))
    }

    async fn exec_emit_claims(&self, args: &Value) -> Result<Value, String> {
        let items = args
            .get("claims")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let mut ids = vec![];
        let mut refused = vec![];
        let mut new = 0usize;
        for item in items {
            let text = item
                .get("text")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if text.is_empty() {
                continue;
            }
            let note = item
                .get("note")
                .or_else(|| item.get("quote"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let module = item.get("module").and_then(|v| v.as_str()).map(String::from);
            // A scenario belongs to the surface it names, else to the task's surface.
            let surface = item
                .get("surface_id")
                .and_then(|v| v.as_str())
                .and_then(|v| SurfaceId::parse(v).ok())
                .or(self.default_surface);
            let source = match &self.document {
                Some((id, passages)) => match document_source(*id, passages, &item) {
                    Ok(source) => source,
                    Err(why) => {
                        refused.push(json!({"text": text, "why": why}));
                        continue;
                    }
                },
                None => ClaimSource::Observation {
                    observation_id: ObservationId::new(),
                    note,
                },
            };
            let c = Claim::new(
                self.deps.project_id,
                text,
                source,
                module,
                surface.into_iter().collect(),
            );
            let (id, added) = store::claims::insert_if_new(&self.deps.store, &c)
                .await
                .map_err(|e| e.to_string())?;
            new += usize::from(added);
            ids.push(id);
        }
        self.claims_recorded.fetch_or(!ids.is_empty(), Ordering::Relaxed);
        Ok(json!({"claim_ids": ids, "new": new, "refused": refused}))
    }

    async fn exec_emit_verdict(&self, args: &Value) -> Result<Value, String> {
        let Some(fid) = opt_any_str(args, &["finding_id", "id"]) else {
            return self.set_claim_verdict_from_args(args, req_str(args, "claim_id")?).await;
        };
        let id = FindingId::parse(&fid).map_err(|e| e.to_string())?;
        if self.browser_lost() {
            return Err(BROWSER_LOST.into());
        }
        let mut finding = store::findings::get(&self.deps.store, id)
            .await
            .map_err(|e| e.to_string())?
            .ok_or("finding not found")?;
        let reproduced = args
            .get("reproduced")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let confidence = args
            .get("confidence")
            .and_then(|v| v.as_f64())
            .unwrap_or(if reproduced { 0.9 } else { 0.8 }) as f32;
        let notes = args
            .get("notes")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let flake_kind = args
            .get("flake_kind")
            .and_then(|v| v.as_str())
            .map(String::from);

        let inconclusive = args
            .get("inconclusive")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        // A judged finding still at Candidate was left there by an inconclusive replay.
        let prior_inconclusive =
            finding.judge.is_some() && finding.status == FindingStatus::Candidate;
        let new_status =
            verdict_status(reproduced, inconclusive, flake_kind.as_deref(), prior_inconclusive);
        let flake_kind = match new_status {
            FindingStatus::Flaky if flake_kind.is_none() => Some("unreplayable".to_string()),
            _ => flake_kind,
        };
        let notes = if inconclusive && !reproduced {
            format!("inconclusive replay: {notes}")
        } else {
            notes
        };

        finding.status = new_status;
        finding.judge = Some(JudgeVerdict {
            reproduced,
            confidence,
            replay_run_id: Some(self.deps.run_id),
            notes: notes.clone(),
            judged_at: chrono::Utc::now(),
        });
        if let Some(fk) = flake_kind {
            finding.flake = Some(FlakeInfo { kind: fk, detail: notes });
        }
        store::findings::upsert(&self.deps.store, &finding)
            .await
            .map_err(|e| e.to_string())?;

        let ev_kind = match new_status {
            FindingStatus::Candidate => None,
            FindingStatus::Flaky => Some(EventKind::FindingFlaky),
            FindingStatus::Rejected => Some(EventKind::FindingRejected),
            _ => Some(EventKind::FindingConfirmed),
        };
        if let Some(ev_kind) = ev_kind {
            self.emit(
                ev_kind,
                json!({"finding_id": id, "reproduced": reproduced, "status": new_status.as_str()}),
            );
        }
        Ok(json!({"ok": true, "finding_id": id, "status": new_status.as_str()}))
    }

    async fn exec_emit_claim_verdict(&self, args: &Value) -> Result<Value, String> {
        let cid = opt_any_str(args, &["claim_id", "id"]).ok_or("claim_id required")?;
        self.set_claim_verdict_from_args(args, cid).await
    }

    async fn set_claim_verdict_from_args(
        &self,
        args: &Value,
        cid: String,
    ) -> Result<Value, String> {
        let claim_id = ClaimId::parse(&cid).map_err(|e| e.to_string())?;
        let verdict = req_str(args, "verdict")?;
        let parsed = ClaimVerdict::parse(&verdict).ok_or("bad verdict")?;
        let reason = args.get("reason").and_then(|v| v.as_str()).map(str::trim);
        if matches!(parsed, ClaimVerdict::Verified | ClaimVerdict::Violated)
            && reason.is_none_or(str::is_empty)
        {
            return Err("a verdict needs `reason`: what you observed".into());
        }
        // The scenario keeps the verdict it had: `not_yet_tested`, or one given while the browser
        // still worked.
        if parsed != ClaimVerdict::NotYetTested && self.browser_lost() {
            return Err(BROWSER_LOST.into());
        }
        // A scenario is only judged by someone who saw the system: with the browser or the network
        // down it stays untested, and is not written off as untestable.
        if parsed != ClaimVerdict::NotYetTested
            && !self.assigned_claims.is_empty()
            && !self.observed.load(Ordering::Relaxed)
        {
            return Err("observe the system before recording a verdict; if it cannot be reached, \
                        record `not_yet_tested`".into());
        }
        let cited = self.cited_evidence(args)?;
        if parsed == ClaimVerdict::Verified {
            self.check_pass(claim_id, reason.unwrap_or_default(), &cited).await?;
        }
        let mut covered = string_array(args, "covered_by");
        covered.extend(self.evidence_lines(&cited).await);
        store::claims::set_verdict(&self.deps.store, claim_id, parsed, reason, &covered)
            .await
            .map_err(|e| e.to_string())?;
        self.emit(
            EventKind::ClaimVerdict,
            json!({"claim_id": claim_id, "verdict": parsed.as_str()}),
        );
        Ok(json!({"ok": true, "claim_id": claim_id, "verdict": parsed.as_str()}))
    }

    /// The calls a verdict names, as positions in this task's evidence.
    fn cited_evidence(&self, args: &Value) -> Result<Vec<usize>, String> {
        let known = self.evidence.lock().unwrap().len();
        string_array(args, "evidence")
            .iter()
            .map(|id| {
                let n = id.trim().trim_start_matches(['E', 'e']).parse::<usize>().ok();
                n.filter(|n| (1..=known).contains(n)).map(|n| n - 1).ok_or_else(|| {
                    format!("no call of this task has the evidence number `{id}`; there are {known}, E1 is the first")
                })
            })
            .collect()
    }

    async fn evidence_lines(&self, cited: &[usize]) -> Vec<String> {
        let task = self.deps.task_id.map(|t| format!(" (task {t})")).unwrap_or_default();
        let lines: Vec<String> = {
            let log = self.evidence.lock().unwrap();
            cited.iter().map(|i| format!("E{} {}{task}", i + 1, log[*i].line())).collect()
        };
        let redacted = self.gateway.redact(&json!(lines), &[]).await;
        serde_json::from_value(redacted).unwrap_or_default()
    }

    /// Refuses a pass that the calls it names do not bear out, or whose reason is another scenario's.
    async fn check_pass(&self, id: ClaimId, reason: &str, cited: &[usize]) -> Result<(), String> {
        let refuse = |why: String| Err(format!("NOT VERIFIED: {why}."));
        let store = &self.deps.store;
        let claim = store::claims::get(store, id)
            .await
            .map_err(|e| e.to_string())?
            .ok_or("no such claim")?;
        let mut surface = None;
        if let Some(sid) = claim.surfaces.first().copied().or(self.default_surface) {
            surface = store::misc::get_surface(store, sid).await.map_err(|e| e.to_string())?;
        }
        let scenario = Scenario {
            text: &claim.text,
            surface: surface.as_ref().map(|s| (&s.kind, s.base.as_deref().unwrap_or_default())),
        };
        let why = objection(&scenario, reason, &self.evidence.lock().unwrap(), cited);
        if let Some(why) = why {
            return refuse(why);
        }
        let twin = store::claims::verified_with_reason(store, self.deps.project_id, id, reason)
            .await
            .map_err(|e| e.to_string())?;
        match twin {
            Some(other) => refuse(format!(
                "this is word for word the reason of another scenario (\"{other}\"). Say what you saw for this one"
            )),
            None => Ok(()),
        }
    }

    async fn exec_ask_operator(&self, args: &Value) -> Result<Value, String> {
        let question = req_str(args, "question")?;
        let options = string_array(args, "options");
        let blocking = args
            .get("blocking")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let q = InboxQuestion {
            id: InboxId::new(),
            project_id: self.deps.project_id,
            run_id: Some(self.deps.run_id),
            question,
            options,
            blocking,
            context_refs: vec![],
            asked_at: chrono::Utc::now(),
        };
        let id = self.deps.inbox.ask(q).await.map_err(|e| e.to_string())?;
        self.emit(
            EventKind::OperatorQuestion,
            json!({"inbox_id": id, "blocking": blocking}),
        );
        if blocking {
            let answer = self
                .deps
                .inbox
                .wait_answer(id, std::time::Duration::from_secs(300))
                .await
                .map_err(|e| e.to_string())?;
            return Ok(json!({"inbox_id": id, "answer": answer}));
        }
        Ok(json!({"inbox_id": id}))
    }

    async fn exec_get_surface_model(&self, args: &Value) -> Result<Value, String> {
        if let Some(sid) = opt_any_str(args, &["surface_id", "surface", "id"]) {
            let id = SurfaceId::parse(&sid).map_err(|e| e.to_string())?;
            let s = store::get_surface(&self.deps.store, id)
                .await
                .map_err(|e| e.to_string())?;
            Ok(json!({"surface": s}))
        } else {
            let surfaces = store::surfaces_for_project(&self.deps.store, self.deps.project_id)
                .await
                .map_err(|e| e.to_string())?;
            Ok(json!({"surfaces": surfaces}))
        }
    }

    async fn exec_get_journey(&self, args: &Value) -> Result<Value, String> {
        let jid = opt_any_str(args, &["journey_id", "id"]).ok_or("journey_id required")?;
        let id = JourneyId::parse(&jid).map_err(|e| e.to_string())?;
        let j = store::get_journey(&self.deps.store, id)
            .await
            .map_err(|e| e.to_string())?;
        Ok(json!({"journey": j}))
    }

    async fn exec_emit_journey(&self, args: &Value) -> Result<Value, String> {
        let j = journey_from_args(args, self.deps.project_id)?;
        store::upsert_journey(&self.deps.store, &j)
            .await
            .map_err(|e| e.to_string())?;
        Ok(json!({"journey_id": j.id}))
    }
}

/// A journey from what a model can know: the ids and timestamps of the record are ours to
/// fill, so only the name and the steps have to come from the call.
fn journey_from_args(args: &Value, project: ProjectId) -> Result<Journey, String> {
    let mut v = args.clone();
    let record = v.as_object_mut().ok_or("bad journey: expected an object")?;
    let keeps_id = record
        .get("id")
        .and_then(Value::as_str)
        .is_some_and(|s| JourneyId::parse(s).is_ok());
    if !keeps_id {
        record.insert("id".into(), json!(JourneyId::new()));
    }
    record.insert("project_id".into(), json!(project));
    let now = chrono::Utc::now();
    record.insert("created_at".into(), json!(now));
    record.insert("updated_at".into(), json!(now));
    for list in ["steps", "cleanup"] {
        let Some(steps) = record.get_mut(list).and_then(Value::as_array_mut) else {
            continue;
        };
        for (i, step) in steps.iter_mut().enumerate() {
            if let Some(step) = step.as_object_mut() {
                step.entry("id").or_insert_with(|| json!(format!("{list}-{}", i + 1)));
            }
        }
    }
    serde_json::from_value(v).map_err(|e| {
        format!("bad journey: {e}. Every step needs a kind: ui {{surface, goal}}, api {{method, path}}, or check {{check_ids}}")
    })
}

#[cfg(test)]
mod journey_args_tests {
    use super::*;

    #[test]
    fn a_name_and_steps_are_enough_to_save_a_journey() {
        let project = ProjectId::new();
        let surface = SurfaceId::new();
        let j = journey_from_args(
            &json!({"name": "buy", "project_id": "made-up", "steps": [
                {"kind": "ui", "surface": surface, "goal": "open a listing"},
                {"kind": "api", "method": "GET", "path": "/health"}
            ]}),
            project,
        )
        .expect("journey");
        assert_eq!(j.project_id, project);
        assert_eq!(j.steps[0].id, "steps-1");
        assert_eq!(j.steps[1].id, "steps-2");
    }

    #[test]
    fn a_step_without_a_kind_is_refused_with_what_a_step_needs() {
        let err = journey_from_args(&json!({"name": "x", "steps": [{"goal": "g"}]}), ProjectId::new())
            .expect_err("no kind");
        assert!(err.contains("kind") && err.contains("ui {surface, goal}"), "{err}");
    }
}

fn string_array(args: &Value, key: &str) -> Vec<String> {
    args.get(key)
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

fn norm(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase()
}

/// The status a Judge verdict moves a finding to. A replay that could not run
/// (request failed, target unreachable, tool error) proves nothing either way: the
/// finding stays a candidate for one more replay, and a second inconclusive replay
/// marks it flaky. Only a replay that ran and did not show the defect rejects it.
pub(crate) fn verdict_status(
    reproduced: bool,
    inconclusive: bool,
    flake_kind: Option<&str>,
    prior_inconclusive: bool,
) -> FindingStatus {
    match flake_kind {
        Some("timeout" | "order-dependent" | "data-dependent") => FindingStatus::Flaky,
        _ if reproduced => FindingStatus::Reproduced,
        _ if inconclusive && prior_inconclusive => FindingStatus::Flaky,
        _ if inconclusive => FindingStatus::Candidate,
        _ => FindingStatus::Rejected,
    }
}

/// Why an `emit_finding` call is not a defect, if it is not: missing expected,
/// actual or steps, expected and actual being the same, a title that reports a pass, or one that reports
/// a test the agent could not run (a gap in the run, not a bug in the target).
pub(crate) fn finding_rejection(title: &str, expected: &str, actual: &str, repro: &[String]) -> Option<String> {
    if expected.is_empty() || actual.is_empty() {
        return Some(
            "emit_finding needs `expected` (what should happen, and why) and `actual` \
             (what the target did). Without both it is not a defect."
                .into(),
        );
    }
    if repro.iter().all(|step| step.trim().is_empty()) {
        return Some(
            "emit_finding needs `repro`: the steps you took, starting with the page, command or tool. \
             For a 404, the first step says which page, tool or document gives that address; \
             an address you guessed is not a defect when it does not exist."
                .into(),
        );
    }
    if norm(expected) == norm(actual) {
        return Some("expected and actual are the same: that is a passing check. Use `note`.".into());
    }
    let t = norm(title);
    let negated = ["missing", "not ", "no ", "without", "fail", "broken", "absent", "lack", "wrong", "incorrect", "invalid", "error", "leak", "expos", "bypass"]
        .iter()
        .any(|w| t.contains(w));
    let last = t.split_whitespace().last().unwrap_or("");
    let reports_pass = ["present", "verified", "passes", "passed", "compliant", "works", "found", "ok"]
        .contains(&last);
    let praises = t.split_whitespace().any(|w| {
        matches!(w, "proper" | "properly" | "correct" | "correctly" | "successful" | "successfully" | "consistent")
    });
    let a = norm(actual);
    let actual_is_expected = ["matches expected", "matches the expected", "as expected", "consistent with expected", "behaves as documented", "works as intended"]
        .iter()
        .any(|w| a.contains(w));
    if (reports_pass || praises || actual_is_expected) && !negated {
        return Some(format!(
            "\"{title}\" reports a check that passed. Findings are defects only; record passes with `note`."
        ));
    }
    if ["could not", "unable to", "not verified", "cannot be verified", "not tested", "incomplete", "not confirmed", "verification blocked", "check blocked"]
        .iter()
        .any(|w| t.contains(w))
    {
        return Some(format!(
            "\"{title}\" describes a test that was not done, which is a gap in this run, not a \
             defect in the target. Note it, then test it another way (browser, API, another persona)."
        ));
    }
    None
}

/// A document claim names the passage it comes from, and its quote is the document's own words:
/// the whole passage when the given quote is not in it.
fn document_source(document_id: DocumentId, passages: &HashMap<String, String>, item: &Value) -> Result<ClaimSource, String> {
    let span_id = item.get("span_id").and_then(Value::as_str).unwrap_or("").trim();
    let passage = passages
        .get(span_id)
        .ok_or_else(|| format!("`span_id` \"{span_id}\" is not a passage of this task"))?;
    let quote = item
        .get("quote")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|q| !q.is_empty() && passage.contains(q))
        .unwrap_or(passage);
    Ok(ClaimSource::Document { document_id, span_id: span_id.into(), quote: quote.into() })
}

/// One bounded, compact page of live claims for a model to read. A project can hold a
/// thousand claims; whole records for all of them do not fit in a prompt.
fn claim_page(claims: Vec<Claim>, surface: Option<SurfaceId>, offset: usize, limit: usize) -> Value {
    let live: Vec<Claim> = claims
        .into_iter()
        .filter(|c| !c.stale && surface.is_none_or(|s| c.surfaces.contains(&s)))
        .collect();
    let total = live.len();
    let page: Vec<Value> = live
        .into_iter()
        .skip(offset)
        .take(limit.clamp(1, 100))
        .map(|c| {
            let text: String = c.text.chars().take(240).collect();
            json!({"id": c.id, "text": text, "module": c.module, "surfaces": c.surfaces, "verdict": c.verdict})
        })
        .collect();
    let next = offset + page.len();
    json!({"total": total, "offset": offset, "next_offset": (next < total).then_some(next), "claims": page})
}

#[cfg(test)]
mod claim_page_tests {
    use super::*;

    #[test]
    fn a_document_claim_quotes_the_passage_it_names() {
        let doc = DocumentId::new();
        let passages = HashMap::from([("sec-1.p1".to_string(), "An expired code is refused with status 401.".to_string())]);
        let quote = |item: Value| match document_source(doc, &passages, &item)? {
            ClaimSource::Document { document_id, span_id, quote } if document_id == doc && span_id == "sec-1.p1" => Ok(quote),
            other => Err(format!("{other:?}")),
        };
        assert_eq!(quote(json!({"span_id": "sec-1.p1", "quote": "refused with status 401"})).unwrap(), "refused with status 401");
        assert_eq!(quote(json!({"span_id": "sec-1.p1", "quote": "invented"})).unwrap(), passages["sec-1.p1"]);
        assert!(quote(json!({"span_id": "sec-9.p1"})).unwrap_err().contains("sec-9.p1"));
        assert!(quote(json!({"text": "no passage"})).is_err());
    }

    fn claim(text: &str, stale: bool) -> Claim {
        let source: ClaimSource = serde_json::from_value(json!({"type": "observation", "observation_id": ObservationId::new(), "note": "seen"}))
            .expect("claim source");
        let mut c = Claim::new(ProjectId::new(), text.to_string(), source, None, Vec::new());
        c.stale = stale;
        c
    }

    #[test]
    fn claims_come_in_compact_pages_without_the_stale_ones() {
        let mut all: Vec<Claim> = (0..150).map(|i| claim(&format!("scenario {i} {}", "x".repeat(500)), false)).collect();
        all.push(claim("set aside", true));

        let first = claim_page(all.clone(), None, 0, 1000);
        assert_eq!(first["total"], 150);
        assert_eq!(first["claims"].as_array().unwrap().len(), 100, "a page is capped");
        assert_eq!(first["next_offset"], 100);
        assert!(first["claims"][0]["text"].as_str().unwrap().len() <= 240);

        let rest = claim_page(all, None, 100, 40);
        assert_eq!(rest["claims"].as_array().unwrap().len(), 40);
        assert_eq!(rest["next_offset"], 140);
    }
}

#[cfg(test)]
mod finding_rejection_tests {
    use super::*;

    fn rejection(title: &str, expected: &str, actual: &str) -> Option<String> {
        finding_rejection(title, expected, actual, &["Open /".to_string()])
    }

    #[test]
    fn a_finding_says_how_to_see_it() {
        let with = |steps: &[&str]| {
            let steps: Vec<String> = steps.iter().map(|s| s.to_string()).collect();
            finding_rejection("Order page answers 404", "the order", "404", &steps)
        };
        for none in [&[][..], &["", "  "][..]] {
            assert!(with(none).is_some_and(|why| why.contains("an address you guessed")));
        }
        assert!(with(&["Open /orders and select the first order"]).is_none());
    }

    #[test]
    fn a_replay_that_could_not_run_does_not_reject() {
        use FindingStatus::*;
        assert_eq!(verdict_status(false, true, None, false), Candidate);
        assert_eq!(verdict_status(false, true, None, true), Flaky);
        assert_eq!(verdict_status(false, false, None, false), Rejected);
        assert_eq!(verdict_status(false, false, None, true), Rejected);
        assert_eq!(verdict_status(true, true, None, true), Reproduced);
        assert_eq!(verdict_status(false, false, Some("timeout"), false), Flaky);
        assert_eq!(verdict_status(false, false, Some("pass"), false), Rejected);
    }

    #[test]
    fn passes_and_harness_gaps_are_refused() {
        let e = "a privacy policy link on every page";
        assert!(rejection("Privacy Policy present", e, "footer links to /privacy").is_some());
        assert!(rejection("Meta tags and Open Graph data present", e, "x").is_some());
        assert!(rejection("Open Graph image dimensions not verified", e, "x").is_some());
        assert!(rejection("Automated geometry and contrast checks incomplete", e, "x").is_some());
        assert!(rejection("Focus order visibility not confirmed", e, "x").is_some());
        assert!(rejection("Login endpoint rejects bad credentials with proper status", e, "401 Invalid credentials").is_some());
        assert!(rejection("Successful user registration returns JWT token", e, "200 with token").is_some());
        assert!(rejection("JSON envelope for unauthenticated calls", e, "Observed envelope matches expected format").is_some());
        // Praise words inside a real defect do not hide it.
        assert!(rejection("Successful login not possible after reset", e, "401").is_none());
        assert!(rejection("Inconsistent response envelope between success and error", e, "two shapes").is_none());
        assert!(rejection("Policy Content Verification Blocked", e, "x").is_some());
        // A defect that blocks users is still a defect.
        assert!(rejection("Checkout blocked by expired session", e, "x").is_none());
        assert!(rejection("Cookie banner", "shown once", "Shown   ONCE").is_some());
    }

    #[test]
    fn a_defect_needs_expected_and_actual() {
        assert!(rejection("Cookie Policy missing", "", "none").is_some());
        assert!(rejection("Cookie Policy missing", "a cookie policy", "").is_some());
    }

    #[test]
    fn real_defects_pass_including_negated_pass_words() {
        let ok = |t: &str| rejection(t, "x is shown", "x is not shown").is_none();
        assert!(ok("Cookie Policy missing"));
        assert!(ok("Duplicate canonical tags with mismatched hosts"));
        assert!(ok("Error envelope leaks internal stack traces"));
        assert!(ok("Terms of service link not present"));
        assert!(ok("No error feedback when login fails"));
        assert!(ok("Share button opens the wrong page on Facebook"));
    }
}
