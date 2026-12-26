//! Deterministic per-cycle squad planner.

use serde::{Deserialize, Serialize};
use t3rnel_power_testing_core::*;
use t3rnel_power_testing_store::DocumentPart;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SquadPlan {
    pub contexts: Vec<ContextPlan>,
    pub tasks: Vec<TaskAssignment>,
    pub rationale: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextPlan {
    pub label: String,
    pub roles: Vec<AgentRole>,
    pub intent: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskAssignment {
    pub context_label: String,
    pub role: AgentRole,
    pub kind: TaskKind,
    pub payload: serde_json::Value,
    pub key: String,
}

/// A listed scenario still waiting for a verdict.
#[derive(Debug, Clone)]
pub struct Scenario {
    pub id: ClaimId,
    pub text: String,
    pub module: Option<String>,
    pub surface: Option<SurfaceId>,
}

/// A finding waiting for the Judge, and the surface it was seen on.
#[derive(Debug, Clone)]
pub struct Candidate {
    pub id: FindingId,
    pub surface: Option<SurfaceId>,
}

#[derive(Debug, Clone, Default)]
pub struct PlanInput {
    pub uncovered_claims: Vec<ClaimId>,
    /// The same claims with what a verifier needs to test them.
    pub untested_scenarios: Vec<Scenario>,
    /// Surfaces whose scenarios have not been listed yet.
    pub surfaces_without_scenarios: Vec<SurfaceId>,
    pub violated_claims: Vec<ClaimId>,
    pub candidate_findings: Vec<Candidate>,
    pub confirmed_findings: Vec<FindingId>,
    pub new_states_by_surface: Vec<(SurfaceId, usize)>,
    pub configured_surfaces: Vec<Surface>,
    pub journeys_due: Vec<JourneyId>,
    pub documents_pending: Vec<DocumentPart>,
    pub mine_lessons: bool,
    pub compute_report: bool,
    pub cycle: u32,
    /// The project's personas. Exploration fans out per persona so signed-in states are
    /// mapped, and adversarial tasks get the list for cross-account authorisation tests.
    pub personas: Vec<Persona>,
}

/// Personas that apply to `s`: those scoped to it, or unscoped ones.
fn personas_for_surface<'a>(personas: &'a [Persona], s: &Surface) -> Vec<&'a Persona> {
    personas
        .iter()
        .filter(|p| p.surfaces.is_empty() || p.surfaces.contains(&s.id))
        .collect()
}

/// What an agent needs to act as a persona: its name, role and the vault entry to log in with.
fn persona_ref(p: &Persona) -> serde_json::Value {
    serde_json::json!({
        "name": p.name,
        "role": p.role,
        "vault_entry": p.credential_refs.first(),
        "locale": p.locale,
        "theme": p.theme,
    })
}

const ARCHIVE_INSTRUCTIONS: &str = "Read every entry of `passages`; together they are one part of \
the document. For each thing a passage says the system does, allows, refuses, limits or shows, \
write one claim: one positive sentence that a test of the running system can prove wrong, \
understandable without the document, with every number and name as written. Record them with \
`emit_claims`, up to 25 per call, each with the `span_id` of its passage, the exact words it \
rests on as `quote`, `module` set to the feature, and `surface_id` from `surfaces` when it is \
clear where it applies. Write no claim from headings, history, plans, open issues, reasons, \
instructions to staff, or how the code is built. Finish when every passage is covered or has \
nothing to test, and say which those were.";

const INVENTORY_INSTRUCTIONS: &str = "List every testable scenario of this surface before \
anything is tested. Visit every page, menu, tab, dialog and form this persona can reach, and \
also look at it signed out. For every control and form write one scenario for the happy path, \
each validation rule (empty, invalid, too long, boundary), each permission rule (what a \
signed-out visitor or another role must not do), each empty and error state, and persistence \
after a reload. You have a limited number of turns: record each page's scenarios as soon as you \
have seen it, before opening the next. Record them with `emit_claims`, up to 25 per call, each as 'As <persona> on \
<page>: when <action>, then <expected result>' with `module` set to the feature. Do not stop \
while any page or control is unlisted. Finish with the number listed and any page you could \
not reach, with the reason.";

const VERIFY_INSTRUCTIONS: &str = "Test every entry in `scenarios`, one at a time, on the real \
system with real input. After each, call `emit_claim_verdict` with its claim_id: `verified` \
only when you observed the expected result (say what you saw, and name in `evidence` the numbers \
of the calls that show it: for a change, the call that made it; for steps on a page, the steps \
and the look afterwards); `violated` when the system \
behaved otherwise (call `emit_finding` first, with claim_ids and repro steps); `untestable` \
only when this surface cannot exercise it, or the entry states no behaviour (say which). \
Never skip an entry and never mark something verified that you did not observe. Reach pages \
through the links, menus and buttons the system shows, or addresses its documentation lists. \
Never guess an address: a 404 on an address nothing links to is not a defect. After an action, \
wait for the page to settle and look again before you decide that nothing happened. For an \
entry about a signed-out page, sign out first: `evaluate` `localStorage.clear(); \
sessionStorage.clear()` and open the page again. A tool that fails is not a reason for \
`untestable`: record `not_yet_tested`, also when something stands in the way of the step itself, \
such as a limit of the account.";

/// Added for a surface no persona owns (an API, a public site) when the project has accounts.
const SIGN_IN_INSTRUCTIONS: &str = " This surface starts signed out. When an entry needs an \
account, act as the matching entry of `personas`: with `fetch_url`, post its credentials to the \
login endpoint as the placeholders {{vault:<vault_entry>/email}} and \
{{vault:<vault_entry>/password}} with `persona` set to its name, then pass the same `persona` on \
every later call; in a browser, use `vault_login`. An entry is not untestable because it needs \
an account.";

/// Added as `protocol` to every task on an MCP server. Without it testers sent a tool's name as
/// the JSON-RPC method and reported the correct "method not found" as a missing tool.
const MCP_PROTOCOL: &str = "This surface is an MCP server: one address that takes JSON-RPC 2.0 \
by POST. Only the protocol's own names are methods: `initialize`, `notifications/initialized`, \
`ping`, `tools/list`, `tools/call`, `resources/list`, `resources/read`, `prompts/list`, \
`prompts/get`. A tool's name is never a method. List the tools with `tools/list` and call one \
with `tools/call`: {\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\
\"<tool>\",\"arguments\":{}}}. The error -32601 for a tool's name sent as the method is the \
correct answer, not a defect. A tool is missing only when `tools/list` does not name it or \
`tools/call` does not know it.";

fn is_mcp(surfaces: &[Surface], id: SurfaceId) -> bool {
    surfaces.iter().any(|s| s.id == id && s.kind == SurfaceKind::Mcp)
}

/// Scenarios a single verifier task takes (`T3PT_VERIFY_BATCH`, default 5).
pub fn verify_batch_size() -> usize {
    env_count("T3PT_VERIFY_BATCH", 5)
}

/// Verifier tasks planned per cycle (`T3PT_VERIFY_BATCHES`, default 8).
pub fn verify_batches_per_cycle() -> usize {
    env_count("T3PT_VERIFY_BATCHES", 8)
}

fn env_count(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .filter(|n| *n > 0)
        .unwrap_or(default)
}

/// The persona that normally uses a surface, if the project has one with credentials.
fn acting_persona<'a>(personas: &'a [Persona], s: &Surface) -> Option<&'a Persona> {
    let wanted = match s.kind {
        SurfaceKind::WebConsumer | SurfaceKind::AndroidConsumer | SurfaceKind::IosConsumer => {
            "customer"
        }
        SurfaceKind::WebProvider | SurfaceKind::AndroidProvider | SurfaceKind::IosProvider => {
            "provider"
        }
        SurfaceKind::WebAdmin => "admin",
        _ => return None,
    };
    personas_for_surface(personas, s)
        .into_iter()
        .find(|p| p.role.as_deref() == Some(wanted) || p.name == wanted)
}

fn surface_payload(s: &Surface, personas: &[Persona]) -> serde_json::Value {
    let persona = acting_persona(personas, s);
    let mut payload = serde_json::json!({
        "surface_id": s.id,
        "surface": s.base.clone().unwrap_or_else(|| s.name.clone()),
        "surface_name": s.name,
        "persona": persona.map(|p| p.name.clone()).unwrap_or_else(|| "anonymous".into()),
    });
    if let Some(entry) = persona.and_then(|p| p.credential_refs.first()) {
        payload["vault_entry"] = serde_json::json!(entry);
    }
    payload
}

/// Batches untested scenarios by surface, one surface after another, so a run reaches
/// every part of the system. The starting point moves each cycle so scenarios that got
/// no verdict do not block the ones behind them.
fn verify_batches<'a>(
    scenarios: &'a [Scenario],
    surfaces: &'a [Surface],
    cycle: u32,
    size: usize,
    limit: usize,
) -> Vec<(&'a Surface, Vec<&'a Scenario>)> {
    // A scenario from a document names no surface: the main web surface takes it.
    let Some(home) = surfaces
        .iter()
        .find(|s| s.kind == SurfaceKind::WebConsumer)
        .or_else(|| surfaces.iter().find(|s| s.kind.is_web()))
        .or_else(|| surfaces.first())
    else {
        return Vec::new();
    };
    let mut queues: Vec<(&Surface, Vec<Vec<&Scenario>>)> = Vec::new();
    for surface in surfaces {
        let mut own: Vec<&Scenario> = scenarios
            .iter()
            .filter(|s| match s.surface {
                Some(id) if surfaces.iter().any(|x| x.id == id) => id == surface.id,
                _ => surface.id == home.id,
            })
            .collect();
        if own.is_empty() {
            continue;
        }
        // Scenarios listed from the running surface come before document sentences.
        own.sort_by_key(|s| (s.surface.is_none(), s.module.clone()));
        let mut batches: Vec<Vec<&Scenario>> = own.chunks(size.max(1)).map(<[_]>::to_vec).collect();
        let start = (cycle.saturating_sub(1) as usize * limit.max(1)) % batches.len();
        batches.rotate_left(start);
        batches.reverse();
        queues.push((surface, batches));
    }
    let mut out = Vec::new();
    while out.len() < limit && queues.iter().any(|(_, q)| !q.is_empty()) {
        for (surface, queue) in &mut queues {
            if out.len() == limit {
                break;
            }
            if let Some(batch) = queue.pop() {
                out.push((*surface, batch));
            }
        }
    }
    out
}

/// Candidate findings sent to the Judge per cycle (`T3PT_JUDGE_PER_CYCLE`, default 12).
pub fn judge_intake() -> usize {
    std::env::var("T3PT_JUDGE_PER_CYCLE")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(12)
}

/// The ratchet (design §11.6): how far a cycle widens its attacks. It rises every
/// two cycles, so later cycles reach input classes and routes cycle 1 did not.
pub fn adversarial_tier(cycle: u32) -> u32 {
    1 + cycle.saturating_sub(1) / 2
}

/// Fuzzing runs on odd cycles and attacks on even ones (and both in cycle 1), for
/// the whole run rather than only its first cycles.
fn fuzz_due(cycle: u32) -> bool {
    cycle % 2 == 1
}

fn attack_due(cycle: u32) -> bool {
    cycle <= 1 || cycle.is_multiple_of(2)
}

/// Surfaces are mapped again every third cycle (unvisited territory, a perturbed
/// seed), besides cycle 1 and any cycle with nothing else to do.
fn explore_due(cycle: u32, idle: bool) -> bool {
    cycle <= 1 || idle || cycle.is_multiple_of(3)
}

fn widen_instruction(tier: u32) -> String {
    format!(
        "Tier {tier}. Earlier cycles already covered the obvious inputs and routes. Use \
         input classes and attack patterns beyond tier {prev}, go to fields, routes, roles \
         and states not yet tried, and report only new defects.",
        prev = tier.saturating_sub(1)
    )
}

fn inspectors_for_surface(kind: &SurfaceKind) -> Vec<AgentRole> {
    if kind.is_web() || kind.is_mobile() {
        let mut roles = vec![
            AgentRole::UxInspector,
            AgentRole::AccessibilityInspector,
            AgentRole::PresentationInspector,
            AgentRole::ContentLocaleInspector,
            AgentRole::DiscoverabilityInspector,
            AgentRole::LegalConsentInspector,
            AgentRole::ResilienceInspector,
        ];
        // A back office is meant to stay out of search engines and link previews;
        // discoverability findings against it are noise.
        if matches!(kind, SurfaceKind::WebAdmin) {
            roles.retain(|r| *r != AgentRole::DiscoverabilityInspector);
        }
        roles
    } else {
        vec![AgentRole::ProtocolInspector, AgentRole::ResilienceInspector]
    }
}

pub fn plan(input: &PlanInput) -> SquadPlan {
    let mut tasks = Vec::new();
    let mut contexts = Vec::new();
    let mut rationale_parts = Vec::new();

    if !input.documents_pending.is_empty() {
        contexts.push(ContextPlan {
            label: "ingest".into(),
            roles: vec![AgentRole::Archivist],
            intent: "ingest pending documents".into(),
        });
        let surfaces: Vec<_> = input
            .configured_surfaces
            .iter()
            .map(|s| serde_json::json!({"surface_id": s.id, "name": s.name}))
            .collect();
        for DocumentPart { document_id, from, to } in &input.documents_pending {
            tasks.push(TaskAssignment {
                context_label: "ingest".into(),
                role: AgentRole::Archivist,
                kind: TaskKind::IngestDocument,
                payload: serde_json::json!({
                    "document_id": document_id,
                    "from": from,
                    "to": to,
                    "surfaces": &surfaces,
                    "instructions": ARCHIVE_INSTRUCTIONS,
                }),
                key: format!("ingest-{document_id}-{from}-{to}"),
            });
        }
        rationale_parts.push(format!("{} document parts to read", input.documents_pending.len()));
    }

    // Listing comes first: tasks are claimed in the order they are planned, and what a
    // surface can do is written down before anything is tested on it.
    let unlisted: Vec<&Surface> = input
        .configured_surfaces
        .iter()
        .filter(|s| input.surfaces_without_scenarios.contains(&s.id))
        .collect();
    if !unlisted.is_empty() {
        contexts.push(ContextPlan {
            label: "inventory".into(),
            roles: vec![AgentRole::Cartographer],
            intent: "list every testable scenario".into(),
        });
        for s in &unlisted {
            let mut payload = surface_payload(s, &input.personas);
            payload["instructions"] = serde_json::json!(INVENTORY_INSTRUCTIONS);
            tasks.push(TaskAssignment {
                context_label: "inventory".into(),
                role: AgentRole::Cartographer,
                kind: TaskKind::InventoryScenarios,
                payload,
                key: format!("inventory-{}", s.id),
            });
        }
        rationale_parts.push(format!("{} surfaces need a scenario list", unlisted.len()));
    }

    // Scenarios are tested once their surface has been listed.
    let listed: Vec<Surface> = input
        .configured_surfaces
        .iter()
        .filter(|s| {
            s.env != EnvironmentTag::Production && !input.surfaces_without_scenarios.contains(&s.id)
        })
        .cloned()
        .collect();
    let batches = verify_batches(
        &input.untested_scenarios,
        &listed,
        input.cycle,
        verify_batch_size(),
        verify_batches_per_cycle(),
    );
    if !batches.is_empty() {
        contexts.push(ContextPlan {
            label: "verify".into(),
            roles: vec![AgentRole::Actor],
            intent: "test listed scenarios".into(),
        });
        let tested: usize = batches.iter().map(|(_, b)| b.len()).sum();
        for (n, (s, batch)) in batches.iter().enumerate() {
            let mut payload = surface_payload(s, &input.personas);
            payload["instructions"] = serde_json::json!(VERIFY_INSTRUCTIONS);
            let accounts: Vec<serde_json::Value> = personas_for_surface(&input.personas, s)
                .into_iter()
                .filter(|p| !p.credential_refs.is_empty())
                .map(persona_ref)
                .collect();
            if acting_persona(&input.personas, s).is_none() && !accounts.is_empty() {
                payload["instructions"] =
                    serde_json::json!(format!("{VERIFY_INSTRUCTIONS}{SIGN_IN_INSTRUCTIONS}"));
                payload["personas"] = serde_json::json!(accounts);
            }
            payload["scenarios"] = batch
                .iter()
                .map(|c| serde_json::json!({"claim_id": c.id, "text": c.text, "module": c.module}))
                .collect();
            tasks.push(TaskAssignment {
                context_label: "verify".into(),
                role: AgentRole::Actor,
                kind: TaskKind::VerifyClaims,
                payload,
                key: format!("verify-{n}-{}", s.id),
            });
        }
        rationale_parts.push(format!(
            "{tested} of {} untested scenarios assigned",
            input.untested_scenarios.len()
        ));
    }

    if !input.new_states_by_surface.is_empty() {
        contexts.push(ContextPlan {
            label: "inspect".into(),
            roles: vec![
                AgentRole::UxInspector,
                AgentRole::AccessibilityInspector,
                AgentRole::PresentationInspector,
                AgentRole::ContentLocaleInspector,
                AgentRole::DiscoverabilityInspector,
                AgentRole::LegalConsentInspector,
                AgentRole::ProtocolInspector,
                AgentRole::ResilienceInspector,
            ],
            intent: "inspect new states".into(),
        });
        // Deterministic baseline pass first across all captured observations.
        tasks.push(TaskAssignment {
            context_label: "inspect".into(),
            role: AgentRole::UxInspector,
            kind: TaskKind::InspectState,
            payload: serde_json::json!({
                "mode": "deterministic",
                "new_states": input.new_states_by_surface,
            }),
            key: "inspect-deterministic".into(),
        });
        // Specialist LLM inspectors routed per surface with newly observed states.
        for (sid, count) in &input.new_states_by_surface {
            let surface = input.configured_surfaces.iter().find(|s| s.id == *sid);
            let roles = surface
                .map(|s| inspectors_for_surface(&s.kind))
                .unwrap_or_else(|| vec![AgentRole::UxInspector, AgentRole::AccessibilityInspector]);
            let surface_label = surface
                .and_then(|s| s.base.clone().or_else(|| Some(s.name.clone())))
                .unwrap_or_else(|| sid.to_string());
            for role in roles {
                tasks.push(TaskAssignment {
                    context_label: "inspect".into(),
                    role,
                    kind: TaskKind::InspectState,
                    payload: serde_json::json!({
                        "mode": "llm",
                        "surface_id": sid,
                        "surface": surface_label,
                        "new_state_count": count,
                    }),
                    key: format!("inspect-{}-{}", role.as_str(), sid),
                });
            }
        }
        rationale_parts.push(format!(
            "{} surfaces have uninspected states",
            input.new_states_by_surface.len()
        ));
    }

    // The Judge reproduces every candidate; this bounds how many start per cycle.
    for Candidate { id: fid, surface } in input.candidate_findings.iter().take(judge_intake()) {
        let mut payload = serde_json::json!({"finding_id": fid, "fresh_context": true});
        if surface.is_some_and(|id| is_mcp(&input.configured_surfaces, id)) {
            payload["protocol"] = serde_json::json!(MCP_PROTOCOL);
        }
        contexts.push(ContextPlan {
            label: format!("judge-{}", fid),
            roles: vec![AgentRole::Judge],
            intent: "reproduce finding".into(),
        });
        tasks.push(TaskAssignment {
            context_label: format!("judge-{}", fid),
            role: AgentRole::Judge,
            kind: TaskKind::ReproduceFinding,
            payload,
            key: format!("judge-{}", fid),
        });
    }
    if !input.candidate_findings.is_empty() {
        rationale_parts.push(format!("{} findings to reproduce", input.candidate_findings.len()));
    }

    if !input.uncovered_claims.is_empty() {
        contexts.push(ContextPlan {
            label: "compose".into(),
            roles: vec![AgentRole::Composer],
            intent: "compose journeys for uncovered claims".into(),
        });
        tasks.push(TaskAssignment {
            context_label: "compose".into(),
            role: AgentRole::Composer,
            kind: TaskKind::ComposeJourney,
            payload: serde_json::json!({
                "claim_ids": input.uncovered_claims.iter().take(10).collect::<Vec<_>>(),
                "variants_wanted": ["happy", "hostile", "repeat"],
            }),
            key: format!("compose-{}", input.uncovered_claims.len()),
        });
        rationale_parts.push(format!("{} uncovered claims", input.uncovered_claims.len()));
    }

    for jid in &input.journeys_due {
        let label = format!("drive-{}", jid);
        contexts.push(ContextPlan {
            label: label.clone(),
            roles: vec![AgentRole::Actor, AgentRole::Witness],
            intent: "drive journey and verify backend context".into(),
        });
        tasks.push(TaskAssignment {
            context_label: label.clone(),
            role: AgentRole::Actor,
            kind: TaskKind::DriveJourney,
            payload: serde_json::json!({"journey_id": jid}),
            key: format!("drive-{}", jid),
        });
        tasks.push(TaskAssignment {
            context_label: label,
            role: AgentRole::Witness,
            kind: TaskKind::WatchContext,
            payload: serde_json::json!({"journey_id": jid}),
            key: format!("witness-{}", jid),
        });
    }
    if !input.journeys_due.is_empty() {
        rationale_parts.push(format!("{} journeys scheduled", input.journeys_due.len()));
    }

    if !input.configured_surfaces.is_empty() {
        let non_prod: Vec<&Surface> = input
            .configured_surfaces
            .iter()
            .filter(|s| s.env != EnvironmentTag::Production)
            .collect();
        let tier = adversarial_tier(input.cycle);
        if !non_prod.is_empty() && (fuzz_due(input.cycle) || attack_due(input.cycle)) {
            contexts.push(ContextPlan {
                label: "adversarial".into(),
                roles: vec![AgentRole::InputFuzzer, AgentRole::RedTeam, AgentRole::ProtocolInspector],
                intent: "bounded input fuzzing and adversarial probing on non-production surfaces".into(),
            });
            for s in non_prod {
                let surface_label = s.base.clone().unwrap_or_else(|| s.name.clone());
                if fuzz_due(input.cycle) {
                    tasks.push(TaskAssignment {
                        context_label: "adversarial".into(),
                        role: AgentRole::InputFuzzer,
                        kind: TaskKind::FuzzTarget,
                        payload: serde_json::json!({
                            "surface_id": s.id,
                            "surface": surface_label,
                            "surface_name": s.name,
                            "tier": tier,
                            "widen": (tier > 1).then(|| widen_instruction(tier)),
                            "personas": personas_for_surface(&input.personas, s)
                                .into_iter()
                                .map(persona_ref)
                                .collect::<Vec<_>>(),
                        }),
                        key: format!("fuzz-{}", s.id),
                    });
                }
                if attack_due(input.cycle) {
                    let attack_role = if s.kind.is_web() || s.kind.is_mobile() {
                        AgentRole::RedTeam
                    } else {
                        AgentRole::ProtocolInspector
                    };
                    tasks.push(TaskAssignment {
                        context_label: "adversarial".into(),
                        role: attack_role,
                        kind: TaskKind::AttackSurface,
                        payload: serde_json::json!({
                            "surface_id": s.id,
                            "surface": surface_label,
                            "surface_name": s.name,
                            "tier": tier,
                            "widen": (tier > 1).then(|| widen_instruction(tier)),
                            "personas": personas_for_surface(&input.personas, s)
                                .into_iter()
                                .map(persona_ref)
                                .collect::<Vec<_>>(),
                        }),
                        key: format!("attack-{}", s.id),
                    });
                }
            }
            rationale_parts.push(format!("adversarial pass, tier {tier}"));
        }
    }

    if explore_due(input.cycle, tasks.is_empty()) && !input.configured_surfaces.is_empty() {
        let revisit = (input.cycle > 1).then_some(
            "Earlier cycles mapped the obvious paths. Prefer links, menus, roles and states \
             not visited before, and deeper flows over the landing pages.",
        );
        contexts.push(ContextPlan {
            label: "explore".into(),
            roles: vec![AgentRole::Cartographer],
            intent: "explore configured surfaces".into(),
        });
        for s in &input.configured_surfaces {
            let surface_label = s.base.clone().unwrap_or_else(|| s.name.clone());
            let entry_points: Vec<String> = s.base.iter().cloned().collect();
            let personas = personas_for_surface(&input.personas, s);
            if personas.is_empty() {
                tasks.push(TaskAssignment {
                    context_label: "explore".into(),
                    role: AgentRole::Cartographer,
                    kind: TaskKind::ExploreSurface,
                    payload: serde_json::json!({
                        "surface_id": s.id,
                        "surface": surface_label,
                        "surface_name": s.name,
                        "entry_points": entry_points,
                        "seed": input.cycle,
                        "revisit": revisit,
                    }),
                    key: format!("explore-{}", s.id),
                });
            }
            for p in personas {
                let mut payload = serde_json::json!({
                    "surface_id": s.id,
                    "surface": surface_label,
                    "surface_name": s.name,
                    "entry_points": entry_points,
                    "persona": p.name,
                    "role": p.role.clone().unwrap_or_else(|| p.name.clone()),
                    "seed": input.cycle,
                    "revisit": revisit,
                });
                if let Some(entry) = p.credential_refs.first() {
                    payload["vault_entry"] = serde_json::json!(entry);
                }
                if let Some(l) = &p.locale {
                    payload["locale"] = serde_json::json!(l);
                }
                if let Some(t) = &p.theme {
                    payload["theme"] = serde_json::json!(t);
                }
                tasks.push(TaskAssignment {
                    context_label: "explore".into(),
                    role: AgentRole::Cartographer,
                    kind: TaskKind::ExploreSurface,
                    payload,
                    key: format!("explore-{}-{}", s.id, p.name),
                });
            }
        }
        rationale_parts.push(format!(
            "{} surfaces queued for mapping",
            input.configured_surfaces.len()
        ));
    }

    if !input.confirmed_findings.is_empty() {
        contexts.push(ContextPlan {
            label: "author-tests".into(),
            roles: vec![AgentRole::Scribe],
            intent: "author regression tests for confirmed findings".into(),
        });
        tasks.push(TaskAssignment {
            context_label: "author-tests".into(),
            role: AgentRole::Scribe,
            kind: TaskKind::AuthorTests,
            payload: serde_json::json!({
                "finding_ids": input.confirmed_findings.iter().take(6).collect::<Vec<_>>(),
            }),
            key: format!("author-tests-c{}", input.cycle),
        });
        rationale_parts.push(format!(
            "{} confirmed findings queued for regression tests",
            input.confirmed_findings.len()
        ));
    }

    if input.compute_report {
        contexts.push(ContextPlan {
            label: "report".into(),
            roles: vec![AgentRole::Reporter],
            intent: "compute coverage and defect summary report".into(),
        });
        tasks.push(TaskAssignment {
            context_label: "report".into(),
            role: AgentRole::Reporter,
            kind: TaskKind::ComputeReport,
            payload: serde_json::json!({"cycle": input.cycle}),
            key: format!("report-c{}", input.cycle),
        });
        rationale_parts.push("report computation".into());
    }

    if input.mine_lessons {
        contexts.push(ContextPlan {
            label: "lore".into(),
            roles: vec![AgentRole::Lorekeeper],
            intent: "mine lessons".into(),
        });
        tasks.push(TaskAssignment {
            context_label: "lore".into(),
            role: AgentRole::Lorekeeper,
            kind: TaskKind::MineLessons,
            payload: serde_json::json!({}),
            key: "mine-lessons".into(),
        });
        rationale_parts.push("lesson mining".into());
    }

    for task in &mut tasks {
        let surface = task.payload["surface_id"].as_str().and_then(|v| SurfaceId::parse(v).ok());
        if surface.is_some_and(|id| is_mcp(&input.configured_surfaces, id)) {
            task.payload["protocol"] = serde_json::json!(MCP_PROTOCOL);
        }
    }

    SquadPlan {
        contexts,
        tasks,
        rationale: rationale_parts.join("; "),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn persona(name: &str, vault: Option<&str>, surfaces: Vec<SurfaceId>) -> Persona {
        serde_json::from_value(serde_json::json!({
            "id": PersonaId::new(),
            "project_id": ProjectId::new(),
            "name": name,
            "role": name,
            "surfaces": surfaces,
            "credential_refs": vault.into_iter().collect::<Vec<_>>(),
        }))
        .expect("persona fixture")
    }

    #[test]
    fn explore_fans_out_per_applicable_persona_with_vault_entry() {
        let s = surface("consumer", Some("https://t.example/app/"));
        let other = SurfaceId::new();
        let plan = plan(&PlanInput {
            configured_surfaces: vec![s.clone()],
            personas: vec![
                persona("anonymous", None, vec![]),
                persona("customer", Some("persona.customer"), vec![s.id]),
                persona("admin", Some("persona.admin"), vec![other]),
            ],
            cycle: 1,
            ..Default::default()
        });
        let explores: Vec<_> = plan
            .tasks
            .iter()
            .filter(|t| t.kind == TaskKind::ExploreSurface)
            .collect();
        assert_eq!(explores.len(), 2, "admin is scoped to another surface");
        let customer = explores
            .iter()
            .find(|t| t.payload["persona"] == "customer")
            .expect("customer explore task");
        assert_eq!(customer.payload["vault_entry"], "persona.customer");
        assert_eq!(customer.key, format!("explore-{}-customer", s.id));
        let anon = explores.iter().find(|t| t.payload["persona"] == "anonymous").unwrap();
        assert!(anon.payload.get("vault_entry").is_none());
        let attack = plan
            .tasks
            .iter()
            .find(|t| t.kind == TaskKind::AttackSurface)
            .expect("attack task on non-prod surface");
        assert_eq!(attack.payload["personas"].as_array().unwrap().len(), 2);
    }

    fn surface(name: &str, base: Option<&str>) -> Surface {
        Surface {
            id: SurfaceId::new(),
            project_id: ProjectId::new(),
            kind: SurfaceKind::WebConsumer,
            name: name.into(),
            base: base.map(String::from),
            package: None,
            driver: None,
            proxy_of: None,
            proxy: false,
            env: EnvironmentTag::Local,
            created_at: chrono::Utc::now(),
        }
    }

    #[test]
    fn every_part_of_a_document_gets_its_own_archivist_task() {
        let s = surface("consumer", None);
        let document_id = DocumentId::new();
        let part = |from, to| DocumentPart { document_id, from, to };
        let plan = plan(&PlanInput {
            documents_pending: vec![part(1, 8), part(9, 12)],
            configured_surfaces: vec![s.clone()],
            cycle: 2,
            ..Default::default()
        });
        let tasks: Vec<_> = plan.tasks.iter().filter(|t| t.kind == TaskKind::IngestDocument).collect();
        assert_eq!(tasks.len(), 2);
        assert_ne!(tasks[0].key, tasks[1].key);
        assert_eq!(tasks[1].payload["document_id"], serde_json::json!(document_id));
        assert_eq!((&tasks[1].payload["from"], &tasks[1].payload["to"]), (&9.into(), &12.into()));
        assert_eq!(tasks[1].payload["surfaces"][0]["surface_id"], serde_json::json!(s.id));
        assert!(tasks[1].payload.get("surface_id").is_none(), "a document is read without a browser");
    }

    #[test]
    fn explore_tasks_carry_surface_label_and_entry_points() {
        let s = surface("consumer-web", Some("https://app.example.com"));
        let sid = s.id;
        let plan = plan(&PlanInput {
            cycle: 1,
            configured_surfaces: vec![s],
            ..Default::default()
        });
        let task = plan
            .tasks
            .iter()
            .find(|t| t.kind == TaskKind::ExploreSurface)
            .expect("explore task");
        assert_eq!(task.payload["surface_id"], serde_json::json!(sid));
        assert_eq!(task.payload["surface"], "https://app.example.com");
        assert_eq!(
            task.payload["entry_points"],
            serde_json::json!(["https://app.example.com"])
        );
    }

    #[test]
    fn explore_tasks_fall_back_to_name_without_base() {
        let s = surface("api-rest", None);
        let plan = plan(&PlanInput {
            cycle: 1,
            configured_surfaces: vec![s],
            ..Default::default()
        });
        let task = plan
            .tasks
            .iter()
            .find(|t| t.kind == TaskKind::ExploreSurface)
            .expect("explore task");
        assert_eq!(task.payload["surface"], "api-rest");
        assert_eq!(task.payload["entry_points"], serde_json::json!([]));
    }

    #[test]
    fn plan_fans_out_specialist_inspectors_adversarial_agents_and_witness() {
        let mut s = surface("provider-web", Some("https://provider.example.test"));
        s.kind = SurfaceKind::WebProvider;
        let sid = s.id;
        let jid = JourneyId::new();
        let fid = FindingId::new();
        let plan = plan(&PlanInput {
            cycle: 1,
            configured_surfaces: vec![s],
            new_states_by_surface: vec![(sid, 2)],
            journeys_due: vec![jid],
            confirmed_findings: vec![fid],
            compute_report: true,
            ..Default::default()
        });
        assert!(plan.tasks.iter().any(|t| {
            t.kind == TaskKind::InspectState && t.payload["mode"] == "deterministic"
        }));
        assert!(plan.tasks.iter().any(|t| {
            t.kind == TaskKind::InspectState
                && t.payload["mode"] == "llm"
                && t.role == AgentRole::AccessibilityInspector
        }));
        assert!(plan.tasks.iter().any(|t| t.kind == TaskKind::FuzzTarget && t.role == AgentRole::InputFuzzer));
        assert!(plan.tasks.iter().any(|t| t.kind == TaskKind::AttackSurface && t.role == AgentRole::RedTeam));
        assert!(plan.tasks.iter().any(|t| t.kind == TaskKind::WatchContext && t.role == AgentRole::Witness));
        assert!(plan.tasks.iter().any(|t| t.kind == TaskKind::AuthorTests && t.role == AgentRole::Scribe));
        assert!(plan.tasks.iter().any(|t| t.kind == TaskKind::ComputeReport && t.role == AgentRole::Reporter));
    }

    #[test]
    fn later_cycles_keep_fuzzing_attacking_and_mapping_at_a_rising_tier() {
        let s = surface("consumer-web", Some("https://app.example.test"));
        let kinds = |cycle: u32| {
            let p = plan(&PlanInput {
                cycle,
                configured_surfaces: vec![s.clone()],
                ..Default::default()
            });
            (
                p.tasks.iter().find(|t| t.kind == TaskKind::FuzzTarget).map(|t| t.payload.clone()),
                p.tasks.iter().find(|t| t.kind == TaskKind::AttackSurface).map(|t| t.payload.clone()),
                p.tasks.iter().find(|t| t.kind == TaskKind::ExploreSurface).map(|t| t.payload.clone()),
            )
        };
        let (f, a, e) = kinds(1);
        assert!(f.is_some() && a.is_some() && e.is_some());
        assert_eq!(f.unwrap()["widen"], serde_json::Value::Null);
        let (f, a, _) = kinds(10);
        assert!(f.is_none());
        let a = a.expect("attack in an even late cycle");
        assert_eq!(a["tier"], 5);
        assert!(a["widen"].as_str().unwrap().contains("Tier 5"));
        let (f, a, e) = kinds(11);
        assert!(a.is_none());
        assert_eq!(f.expect("fuzz in an odd late cycle")["tier"], 6);
        // Cycle 11 has fuzz work, so it does not re-map; cycle 12 does.
        assert!(e.is_none());
        let (_, _, e) = kinds(12);
        let e = e.expect("re-map every third cycle");
        assert_eq!(e["seed"], 12);
        assert!(e["revisit"].as_str().is_some());
    }

    #[test]
    fn the_composer_asks_for_happy_hostile_and_repeat_variants() {
        let p = plan(&PlanInput {
            cycle: 3,
            uncovered_claims: vec![ClaimId::new()],
            ..Default::default()
        });
        let t = p.tasks.iter().find(|t| t.kind == TaskKind::ComposeJourney).unwrap();
        assert_eq!(t.payload["variants_wanted"], serde_json::json!(["happy", "hostile", "repeat"]));
    }

    #[test]
    fn production_surfaces_do_not_receive_fuzz_or_attack_tasks() {
        let mut prod = surface("prod-web", Some("https://app.example.com"));
        prod.env = EnvironmentTag::Production;
        let plan = plan(&PlanInput {
            cycle: 1,
            configured_surfaces: vec![prod],
            ..Default::default()
        });
        assert!(!plan.tasks.iter().any(|t| matches!(t.kind, TaskKind::FuzzTarget | TaskKind::AttackSurface)));
    }

    #[test]
    fn admin_surfaces_get_no_discoverability_inspector() {
        let admin = inspectors_for_surface(&SurfaceKind::WebAdmin);
        assert!(!admin.contains(&AgentRole::DiscoverabilityInspector));
        assert!(admin.contains(&AgentRole::AccessibilityInspector));
        let public = inspectors_for_surface(&SurfaceKind::WebPublic);
        assert!(public.contains(&AgentRole::DiscoverabilityInspector));
    }

    fn scenario(surface: Option<SurfaceId>, n: usize) -> Scenario {
        Scenario {
            id: ClaimId::new(),
            text: format!("scenario {n}"),
            module: None,
            surface,
        }
    }

    #[test]
    fn scenarios_are_listed_before_they_are_tested() {
        let s = surface("consumer-web", Some("https://test.example.com/app/"));
        let input = PlanInput {
            cycle: 1,
            configured_surfaces: vec![s.clone()],
            surfaces_without_scenarios: vec![s.id],
            untested_scenarios: vec![scenario(None, 1)],
            ..Default::default()
        };
        let p = plan(&input);
        assert_eq!(
            p.tasks.first().map(|t| &t.kind),
            Some(&TaskKind::InventoryScenarios),
            "the list is made before any testing is claimed"
        );
        assert!(!p.tasks.iter().any(|t| t.kind == TaskKind::VerifyClaims));
    }

    #[test]
    fn every_scenario_reaches_a_verifier_across_cycles() {
        let a = surface("consumer-web", Some("https://test.example.com/app/"));
        let mut b = surface("admin-web", Some("https://test.example.com/admin/"));
        b.kind = SurfaceKind::WebAdmin;
        let scenarios: Vec<Scenario> = (0..23)
            .map(|n| scenario(Some(if n % 3 == 0 { b.id } else { a.id }), n))
            .collect();
        let surfaces = [a, b.clone()];
        let mut seen = std::collections::HashSet::new();
        for cycle in 1..=12 {
            let batches = verify_batches(&scenarios, &surfaces, cycle, 3, 2);
            assert!(batches.len() <= 2);
            assert!(batches.iter().all(|(_, batch)| batch.len() <= 3));
            seen.extend(batches.iter().flat_map(|(_, batch)| batch.iter().map(|s| s.id)));
        }
        assert_eq!(seen.len(), scenarios.len());
        // Both surfaces are served in the first cycle, not one after the other.
        let first = verify_batches(&scenarios, &surfaces, 1, 3, 2);
        assert!(first.iter().any(|(s, _)| s.id == b.id));
        assert!(first.iter().any(|(s, _)| s.id != b.id));
    }

    #[test]
    fn verifiers_of_a_signed_out_surface_are_told_which_accounts_to_use() {
        let mut api = surface("api", Some("https://test.example.com/api"));
        api.kind = SurfaceKind::ApiRest;
        let web = surface("consumer-web", Some("https://test.example.com/app/"));
        let personas = vec![
            persona("anonymous", None, vec![]),
            persona("customer", Some("persona.customer"), vec![]),
        ];
        let plan = plan(&PlanInput {
            cycle: 2,
            configured_surfaces: vec![api.clone(), web.clone()],
            personas,
            untested_scenarios: vec![scenario(Some(api.id), 1), scenario(Some(web.id), 2)],
            ..Default::default()
        });
        let task = |id: SurfaceId| {
            plan.tasks
                .iter()
                .find(|t| t.kind == TaskKind::VerifyClaims && t.payload["surface_id"] == serde_json::json!(id))
                .expect("verify task")
        };
        let on_api = task(api.id);
        assert_eq!(on_api.payload["persona"], "anonymous");
        assert_eq!(on_api.payload["personas"].as_array().unwrap().len(), 1, "only real accounts");
        assert_eq!(on_api.payload["personas"][0]["vault_entry"], "persona.customer");
        assert!(on_api.payload["instructions"].as_str().unwrap().contains("persona"));
        // The browser of a surface with an owner is already signed in by the engine.
        assert!(task(web.id).payload.get("personas").is_none());
    }

    #[test]
    fn every_task_on_an_mcp_server_says_how_tools_are_called() {
        let mut mcp = surface("mcp-server", Some("https://test.example.com/mcp"));
        mcp.kind = SurfaceKind::Mcp;
        let web = surface("consumer-web", Some("https://test.example.com/app/"));
        let on = |id: SurfaceId| Candidate { id: FindingId::new(), surface: Some(id) };
        let (of_mcp, of_web) = (on(mcp.id), on(web.id));
        let input = PlanInput {
            cycle: 1,
            configured_surfaces: vec![mcp.clone(), web.clone()],
            untested_scenarios: vec![scenario(Some(mcp.id), 1), scenario(Some(web.id), 2)],
            candidate_findings: vec![of_mcp.clone(), of_web],
            new_states_by_surface: vec![(mcp.id, 1), (web.id, 1)],
            ..Default::default()
        };
        let unlisted = PlanInput { surfaces_without_scenarios: vec![mcp.id, web.id], ..input.clone() };
        let mut kinds = Vec::new();
        for t in plan(&input).tasks.into_iter().chain(plan(&unlisted).tasks) {
            let ours = t.payload["surface_id"] == serde_json::json!(mcp.id)
                || t.payload["finding_id"] == serde_json::json!(of_mcp.id);
            let told = t.payload["protocol"].as_str().unwrap_or_default();
            assert_eq!(told.contains("`tools/list`") && told.contains("`tools/call`"), ours, "{}", t.key);
            if ours {
                kinds.push(t.kind);
            }
        }
        for kind in [
            TaskKind::InventoryScenarios,
            TaskKind::VerifyClaims,
            TaskKind::ReproduceFinding,
            TaskKind::FuzzTarget,
            TaskKind::AttackSurface,
            TaskKind::ExploreSurface,
            TaskKind::InspectState,
        ] {
            assert!(kinds.contains(&kind), "{kind:?} was not planned for the MCP server");
        }
    }

    #[test]
    fn the_judge_takes_a_dozen_candidates_per_cycle_by_default() {
        assert_eq!(judge_intake(), 12);
    }
}
