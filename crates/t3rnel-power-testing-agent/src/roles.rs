//! Role cards and task-kind routing across all 22 agent roles.

use crate::prompts::{self, PromptOverrides, PromptVars};
use t3rnel_power_testing_core::{AgentRole, TaskKind};

pub struct RoleCard {
    pub role: AgentRole,
    pub title: &'static str,
    pub summary: &'static str,
    pub task_kinds: &'static [TaskKind],
    pub tools: &'static [&'static str],
}

const ACTOR_TOOLS: &[&str] = &[
    "nav",
    "snapshot",
    "click",
    "fill",
    "type",
    "select",
    "press",
    "scroll",
    "wait_for",
    "screenshot",
    "evaluate",
    "vault_login",
    "observe",
    "fetch_url",
    "get_claims",
    "emit_finding",
    "emit_claim_verdict",
    "note",
    "finish",
];
const CARTOGRAPHER_TOOLS: &[&str] = &[
    "nav",
    "snapshot",
    "click",
    "fill",
    "type",
    "select",
    "press",
    "scroll",
    "wait_for",
    "screenshot",
    "evaluate",
    "vault_login",
    "observe",
    "fetch_url",
    "run_scanner",
    "emit_finding",
    "emit_claims",
    "note",
    "finish",
];
const FUZZ_TOOLS: &[&str] = &[
    "nav",
    "snapshot",
    "click",
    "fill",
    "type",
    "select",
    "press",
    "scroll",
    "wait_for",
    "observe",
    "fetch_url",
    "run_scanner",
    "emit_finding",
    "note",
    "finish",
];
const INSPECT_TOOLS: &[&str] = &[
    "get_observation",
    "get_artefact",
    "emit_finding",
    "emit_claim_verdict",
    "note",
    "finish",
];
/// Inspectors whose design toolbelt includes a browser (keyboard passes, viewports,
/// consent banners, throttling) drive the page themselves as well as reading observations.
const BROWSER_INSPECT_TOOLS: &[&str] = &[
    "nav",
    "snapshot",
    "click",
    "fill",
    "type",
    "select",
    "press",
    "scroll",
    "wait_for",
    "screenshot",
    "evaluate",
    "vault_login",
    "observe",
    "fetch_url",
    "get_observation",
    "get_artefact",
    "emit_finding",
    "emit_claim_verdict",
    "note",
    "finish",
];
const RED_TEAM_TOOLS: &[&str] = &[
    "nav",
    "snapshot",
    "click",
    "fill",
    "type",
    "select",
    "press",
    "scroll",
    "wait_for",
    "screenshot",
    "evaluate",
    "vault_login",
    "observe",
    "fetch_url",
    "run_scanner",
    "get_observation",
    "emit_finding",
    "note",
    "finish",
];
const COMPOSE_TOOLS: &[&str] = &[
    "get_claims",
    "get_surface_model",
    "get_personas",
    "emit_journey",
    "emit_claim_verdict",
    "note",
    "finish",
];
const JUDGE_TOOLS: &[&str] = &[
    "get_finding",
    "replay_finding",
    "get_observation",
    "emit_verdict",
    "emit_claim_verdict",
    "note",
    "finish",
];
const AUTHOR_TOOLS: &[&str] = &[
    "get_trace",
    "get_journey",
    "emit_test_file",
    "note",
    "finish",
];
const SCRIBE_TOOLS: &[&str] = &[
    "get_run_summary",
    "get_findings",
    "get_claims",
    "emit_report",
    "ask_operator",
    "note",
    "finish",
];
const RESEARCH_TOOLS: &[&str] = &[
    "fetch_url",
    "search_docs",
    "emit_claims",
    "ask_operator",
    "note",
    "finish",
];

pub fn role_card(role: AgentRole) -> RoleCard {
    use AgentRole::*;
    use TaskKind::*;
    match role {
        Conductor => RoleCard {
            role,
            title: "Conductor",
            summary: "Plans cycles, delegates squads, monitors saturation, evaluates gates.",
            task_kinds: &[ComputeReport, MineLessons, Assist, AskOperator],
            tools: SCRIBE_TOOLS,
        },
        Archivist => RoleCard {
            role,
            title: "Archivist",
            summary: "Ingests specs/docs and extracts source-grounded testable claims.",
            task_kinds: &[IngestDocument],
            tools: RESEARCH_TOOLS,
        },
        Cartographer => RoleCard {
            role,
            title: "Cartographer",
            summary: "Maps screens, routes, transitions, and dead ends across surfaces.",
            task_kinds: &[ExploreSurface, InventoryScenarios],
            tools: CARTOGRAPHER_TOOLS,
        },
        Composer => RoleCard {
            role,
            title: "Composer",
            summary: "Synthesizes cross-surface multi-persona journeys from claims.",
            task_kinds: &[ComposeJourney],
            tools: COMPOSE_TOOLS,
        },
        Actor => RoleCard {
            role,
            title: "Actor",
            summary: "Executes journeys and goal-driven flows on web and mobile targets.",
            task_kinds: &[DriveJourney, DriveGoal, RedriveState, VerifyClaims],
            tools: ACTOR_TOOLS,
        },
        Witness => RoleCard {
            role,
            title: "Witness",
            summary: "Verifies backend DB rows, logs, events, and mail taps.",
            task_kinds: &[WatchContext],
            tools: &[
                "get_trace",
                "get_observation",
                "emit_claim_verdict",
                "note",
                "finish",
            ],
        },
        UxInspector => inspector_card(
            role,
            "UX Inspector",
            "Audits layout, interaction flows, and usability ergonomics.",
            INSPECT_TOOLS,
        ),
        PresentationInspector => inspector_card(
            role,
            "Presentation Inspector",
            "Checks visual rendering, clipping, placeholders, and formatting.",
            BROWSER_INSPECT_TOOLS,
        ),
        AccessibilityInspector => inspector_card(
            role,
            "Accessibility Inspector",
            "Evaluates WCAG 2.2 AA contrast, focus order, ARIA, and keyboard support.",
            BROWSER_INSPECT_TOOLS,
        ),
        ContentLocaleInspector => inspector_card(
            role,
            "Content & Locale Inspector",
            "Checks i18n strings, RTL layout, and regional number/date formats.",
            BROWSER_INSPECT_TOOLS,
        ),
        InputFuzzer => RoleCard {
            role,
            title: "Input Fuzzer",
            summary: "Fuzzes inputs with boundary values, malformed payloads, and unicode edges.",
            task_kinds: &[FuzzTarget],
            tools: FUZZ_TOOLS,
        },
        DiscoverabilityInspector => inspector_card(
            role,
            "Discoverability Inspector",
            "Evaluates navigation clarity, search relevance, empty states, and recovery.",
            BROWSER_INSPECT_TOOLS,
        ),
        LegalConsentInspector => inspector_card(
            role,
            "Legal & Consent Inspector",
            "Verifies consent flows, policy links, and regional compliance claims.",
            BROWSER_INSPECT_TOOLS,
        ),
        ProtocolInspector => RoleCard {
            role,
            title: "Protocol Inspector",
            summary: "Audits HTTP/API contracts, error shapes, pagination, and idempotency.",
            task_kinds: &[InspectState, AttackSurface],
            tools: &[
                "fetch_url",
                "run_scanner",
                "get_observation",
                "emit_finding",
                "emit_claim_verdict",
                "note",
                "finish",
            ],
        },
        ResilienceInspector => RoleCard {
            role,
            title: "Resilience Inspector",
            summary: "Probes slow responses, retries, duplicate submissions, and expired sessions.",
            task_kinds: &[InspectState, AttackSurface],
            tools: BROWSER_INSPECT_TOOLS,
        },
        RedTeam => RoleCard {
            role,
            title: "Red Team",
            summary: "Tests bounded auth bypass, IDOR, injection, and privilege escalation.",
            task_kinds: &[AttackSurface, FuzzTarget],
            tools: RED_TEAM_TOOLS,
        },
        Judge => RoleCard {
            role,
            title: "Judge",
            summary:
                "Independently reproduces findings in a fresh context and emits final verdicts.",
            task_kinds: &[ReproduceFinding],
            tools: JUDGE_TOOLS,
        },
        Scribe => RoleCard {
            role,
            title: "Scribe",
            summary: "Authors deterministic regression tests (Playwright, Maestro, k6, HTTP).",
            task_kinds: &[ComputeReport, AuthorTests],
            tools: AUTHOR_TOOLS,
        },
        Saboteur => RoleCard {
            role,
            title: "Saboteur",
            summary: "Mutates authored tests to verify assertions actually catch regressions.",
            task_kinds: &[SabotageTests],
            tools: AUTHOR_TOOLS,
        },
        Mender => RoleCard {
            role,
            title: "Mender",
            summary: "Proposes minimal patches with rationale for confirmed defects.",
            task_kinds: &[ProposeFix],
            tools: AUTHOR_TOOLS,
        },
        Reporter => RoleCard {
            role,
            title: "Reporter",
            summary: "Computes coverage rollups, regression diffs, and release gate reports.",
            task_kinds: &[ComputeReport],
            tools: SCRIBE_TOOLS,
        },
        Lorekeeper => RoleCard {
            role,
            title: "Lorekeeper",
            summary: "Mines completed cycles for sharp, reusable experience lessons.",
            task_kinds: &[MineLessons],
            tools: &["get_run_summary", "get_trace", "note", "finish"],
        },
    }
}

fn inspector_card(
    role: AgentRole,
    title: &'static str,
    summary: &'static str,
    tools: &'static [&'static str],
) -> RoleCard {
    RoleCard {
        role,
        title,
        summary,
        task_kinds: &[TaskKind::InspectState],
        tools,
    }
}

pub fn roles_for_task(kind: TaskKind) -> Vec<AgentRole> {
    AgentRole::all()
        .iter()
        .copied()
        .filter(|r| role_card(*r).task_kinds.contains(&kind))
        .collect()
}

/// System prompt with default placeholder values (everything `unspecified`).
pub fn system_prompt_for(role: AgentRole) -> String {
    system_prompt_for_vars(role, &PromptVars::default())
}

/// System prompt with caller-supplied placeholder values (project, run_id,
/// persona, surface, mission, budget, …).
pub fn system_prompt_for_vars(role: AgentRole, vars: &PromptVars) -> String {
    system_prompt_for_vars_over(role, vars, None)
}

/// `system_prompt_for_vars` with approved prompt-version overrides.
pub fn system_prompt_for_vars_over(
    role: AgentRole,
    vars: &PromptVars,
    overrides: Option<&PromptOverrides>,
) -> String {
    let card = role_card(role);
    prompts::system_prompt_over(role, card.tools, vars, overrides)
}

#[cfg(test)]
mod gateway_parity_tests {
    use super::*;
    use t3rnel_power_testing_gateway::{CompiledPolicy, GatewayPolicy};

    /// Every tool a role card offers the model must pass the gateway's default policy;
    /// otherwise the agent is handed a tool whose every call is refused.
    #[test]
    fn every_role_card_tool_is_permitted_by_the_default_gateway_policy() {
        let policy = CompiledPolicy::compile(GatewayPolicy::baseline(vec![], vec![]));
        let mut drift = Vec::new();
        for role in AgentRole::all() {
            for tool in role_card(*role).tools {
                if !policy.tool_allowed(*role, tool) {
                    drift.push(format!("{}:{}", role.as_str(), tool));
                }
            }
        }
        assert!(drift.is_empty(), "tools offered but refused by the gateway: {drift:?}");
    }
}
