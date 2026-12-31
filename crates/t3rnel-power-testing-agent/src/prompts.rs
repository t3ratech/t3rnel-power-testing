//! Prompt templates and `{{placeholder}}` rendering; `{{vault:...}}` refs are never substituted.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use t3rnel_power_testing_core::AgentRole;

pub const CONSTITUTION: &str = include_str!("../../../knowledge/prompts/constitution.md");

fn role_prompt(role: AgentRole) -> &'static str {
    match role {
        AgentRole::Conductor => include_str!("../../../knowledge/prompts/conductor.md"),
        AgentRole::Archivist => include_str!("../../../knowledge/prompts/archivist.md"),
        AgentRole::Cartographer => include_str!("../../../knowledge/prompts/cartographer.md"),
        AgentRole::Composer => include_str!("../../../knowledge/prompts/composer.md"),
        AgentRole::Actor => include_str!("../../../knowledge/prompts/actor.md"),
        AgentRole::Witness => include_str!("../../../knowledge/prompts/witness.md"),
        AgentRole::UxInspector => include_str!("../../../knowledge/prompts/ux-inspector.md"),
        AgentRole::PresentationInspector => {
            include_str!("../../../knowledge/prompts/presentation-inspector.md")
        }
        AgentRole::AccessibilityInspector => {
            include_str!("../../../knowledge/prompts/accessibility-inspector.md")
        }
        AgentRole::ContentLocaleInspector => {
            include_str!("../../../knowledge/prompts/content-locale-inspector.md")
        }
        AgentRole::InputFuzzer => include_str!("../../../knowledge/prompts/input-fuzzer.md"),
        AgentRole::DiscoverabilityInspector => {
            include_str!("../../../knowledge/prompts/discoverability-inspector.md")
        }
        AgentRole::LegalConsentInspector => {
            include_str!("../../../knowledge/prompts/legal-consent-inspector.md")
        }
        AgentRole::ProtocolInspector => {
            include_str!("../../../knowledge/prompts/protocol-inspector.md")
        }
        AgentRole::ResilienceInspector => {
            include_str!("../../../knowledge/prompts/resilience-inspector.md")
        }
        AgentRole::RedTeam => include_str!("../../../knowledge/prompts/red-team.md"),
        AgentRole::Judge => include_str!("../../../knowledge/prompts/judge.md"),
        AgentRole::Scribe => include_str!("../../../knowledge/prompts/scribe.md"),
        AgentRole::Saboteur => include_str!("../../../knowledge/prompts/saboteur.md"),
        AgentRole::Mender => include_str!("../../../knowledge/prompts/mender.md"),
        AgentRole::Reporter => include_str!("../../../knowledge/prompts/reporter.md"),
        AgentRole::Lorekeeper => include_str!("../../../knowledge/prompts/lorekeeper.md"),
    }
}

/// Values substituted into `{{placeholder}}` tokens. Unset fields render as
/// `unspecified` so prompts never leak raw template syntax to the model.
#[derive(Debug, Clone, Default)]
pub struct PromptVars {
    pub project: Option<String>,
    pub env: Option<String>,
    pub run_id: Option<String>,
    pub run_tag: Option<String>,
    pub persona: Option<String>,
    pub role: Option<String>,
    pub surface: Option<String>,
    pub locale: Option<String>,
    pub theme: Option<String>,
    pub viewport: Option<String>,
    pub mission: Option<String>,
    pub budget: Option<String>,
    pub tools: Option<String>,
    pub schema: Option<String>,
    pub context: Option<String>,
}

impl PromptVars {
    /// Pull placeholder values out of a task payload (`project`, `env`,
    /// `run_id`, `persona`, `surface`, `locale`, `theme`, `viewport`,
    /// `mission`/`goal`, `budget`, `run_tag`).
    pub fn from_payload(payload: &Value) -> Self {
        let get = |k: &str| payload.get(k).and_then(Value::as_str).map(String::from);
        Self {
            project: get("project"),
            env: get("env"),
            run_id: get("run_id"),
            run_tag: get("run_tag"),
            persona: get("persona"),
            surface: get("surface"),
            locale: get("locale"),
            theme: get("theme"),
            viewport: get("viewport"),
            mission: get("mission").or_else(|| get("goal")),
            budget: get("budget"),
            context: get("context"),
            ..Default::default()
        }
    }
}

const UNSPECIFIED: &str = "unspecified";

fn val(v: &Option<String>) -> &str {
    v.as_deref().unwrap_or(UNSPECIFIED)
}

/// Replace every known `{{key}}` token. `{{vault:...}}` and unknown tokens are
/// left untouched — vault references must survive into tool arguments.
pub fn render(template: &str, vars: &PromptVars) -> String {
    let mut out = template.to_string();
    let pairs: [(&str, &str); 15] = [
        ("project", val(&vars.project)),
        ("env", val(&vars.env)),
        ("run_id", val(&vars.run_id)),
        ("run_tag", val(&vars.run_tag)),
        ("persona", val(&vars.persona)),
        ("role", val(&vars.role)),
        ("surface", val(&vars.surface)),
        ("locale", val(&vars.locale)),
        ("theme", val(&vars.theme)),
        ("viewport", val(&vars.viewport)),
        ("mission", val(&vars.mission)),
        ("budget", val(&vars.budget)),
        ("tools", val(&vars.tools)),
        ("schema", val(&vars.schema)),
        ("context", val(&vars.context)),
    ];
    for (k, v) in pairs {
        out = out.replace(&format!("{{{{{k}}}}}"), v);
    }
    out
}

/// Full system prompt for a role: rendered constitution + rendered role prompt
/// + the output contract trailer.
pub fn system_prompt(role: AgentRole, card_tools: &[&str], vars: &PromptVars) -> String {
    system_prompt_over(role, card_tools, vars, None)
}

/// Approved prompt bodies overriding the embedded seeds. `role_body` applies
/// only to the role being prompted; `constitution` applies to every role.
#[derive(Debug, Clone, Default)]
pub struct PromptOverrides {
    pub constitution: Option<String>,
    pub role_body: Option<String>,
}

impl PromptOverrides {
    /// Builds overrides for `role` from `(subject, body)` pairs where subject
    /// is `constitution` or a role slug (`AgentRole::as_str`).
    pub fn for_role(bodies: &[(String, String)], role: AgentRole) -> Self {
        let slug = role.as_str();
        Self {
            constitution: bodies
                .iter()
                .find(|(s, _)| s == t3rnel_power_testing_store::prompts::SUBJECT_CONSTITUTION)
                .map(|(_, b)| b.clone()),
            role_body: bodies
                .iter()
                .find(|(s, _)| s == slug)
                .map(|(_, b)| b.clone()),
        }
    }
}

/// `system_prompt` with optional approved-version overrides.
pub fn system_prompt_over(
    role: AgentRole,
    card_tools: &[&str],
    vars: &PromptVars,
    overrides: Option<&PromptOverrides>,
) -> String {
    let mut v = vars.clone();
    if v.role.is_none() {
        v.role = Some(role.as_str().to_string());
    }
    if v.tools.is_none() {
        v.tools = Some(card_tools.join(", "));
    }
    if v.schema.is_none() {
        v.schema = Some(
            "a `finish` tool call whose `data` object carries your structured result \
             (summary, findings/claims/verdicts as applicable) and `goal_achieved`"
                .to_string(),
        );
    }
    let constitution_src = overrides
        .and_then(|o| o.constitution.as_deref())
        .unwrap_or(CONSTITUTION);
    let role_src = overrides
        .and_then(|o| o.role_body.as_deref())
        .unwrap_or_else(|| role_prompt(role));
    let constitution = render(constitution_src, &v);
    let role_body = render(role_src, &v);
    format!(
        "{constitution}\n\n---\n\n{role_body}\n\nOUTPUT CONTRACT: produce only the JSON required by \
         {} via the finish tool. No prose outside it.\n\nAVAILABLE TOOLS: {}\n\nTODAY'S DATE: {} (UTC)",
        val(&v.schema),
        val(&v.tools),
        chrono::Utc::now().format("%Y-%m-%d")
    )
}

const KNOWN_PLACEHOLDERS: &[&str] = &[
    "project", "env", "run_id", "run_tag", "persona", "role", "surface", "locale", "theme",
    "viewport", "mission", "budget", "tools", "schema", "context",
];

const MAX_PROMPT_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LintIssue {
    pub severity: String,
    pub rule: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LintReport {
    pub passed: bool,
    pub issues: Vec<LintIssue>,
}

/// Static lint for a proposed prompt body. Errors block approval; warnings
/// are reported but do not.
pub fn lint_prompt(subject: &str, body: &str) -> LintReport {
    let mut issues = Vec::new();
    let mut error = |rule: &str, detail: String| {
        issues.push(LintIssue {
            severity: "error".into(),
            rule: rule.into(),
            detail,
        });
    };
    let trimmed = body.trim();
    if trimmed.is_empty() {
        error("empty", "prompt body is empty".into());
    }
    if body.len() > MAX_PROMPT_BYTES {
        error(
            "size",
            format!("prompt body exceeds {} bytes", MAX_PROMPT_BYTES),
        );
    }

    // Every {{token}} must be a known placeholder or a {{vault:...}} reference.
    let mut rest = body;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            error("unbalanced-braces", "unclosed '{{' token".into());
            break;
        };
        let token = after[..end].trim();
        let known = KNOWN_PLACEHOLDERS.contains(&token)
            || token.strip_prefix("vault:").is_some_and(|n| !n.is_empty());
        if !known {
            error(
                "unknown-placeholder",
                format!("unknown placeholder '{{{{{token}}}}}'"),
            );
        }
        rest = &after[end + 2..];
    }

    // Role prompts keep the seed structure markers; constitution keeps C-rules.
    if subject == t3rnel_power_testing_store::prompts::SUBJECT_CONSTITUTION {
        for marker in ["C1", "C13"] {
            if !body.contains(marker) {
                issues.push(LintIssue {
                    severity: "warning".into(),
                    rule: "missing-marker".into(),
                    detail: format!("constitution lacks '{marker}' rule block"),
                });
            }
        }
    } else {
        for marker in ["ROLE:", "PROCEDURE", "DONE WHEN"] {
            if !body.contains(marker) {
                issues.push(LintIssue {
                    severity: "warning".into(),
                    rule: "missing-marker".into(),
                    detail: format!("role prompt lacks '{marker}' section"),
                });
            }
        }
    }

    LintReport {
        passed: !issues.iter().any(|i| i.severity == "error"),
        issues,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvalCheck {
    pub name: String,
    pub ok: bool,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvalReport {
    pub passed: bool,
    pub mode: String,
    pub checks: Vec<EvalCheck>,
}

fn fixture_vars() -> PromptVars {
    PromptVars {
        project: Some("demo".into()),
        env: Some("local".into()),
        run_id: Some("run-1".into()),
        run_tag: Some("rt-1".into()),
        persona: Some("customer".into()),
        role: Some("actor".into()),
        surface: Some("web.consumer".into()),
        locale: Some("en".into()),
        theme: Some("light".into()),
        viewport: Some("1280x800".into()),
        mission: Some("complete checkout".into()),
        budget: Some("100 steps".into()),
        tools: Some("nav, click, finish".into()),
        schema: Some("finish JSON".into()),
        context: Some("db+logs".into()),
    }
}

/// Deterministic static eval: render the proposal with fixture vars and
/// verify placeholders resolve, required markers survive, and (for role
/// prompts) the composed system prompt keeps the output contract. Live
/// seeded-defect evaluation requires an LLM and runs out of band.
pub fn eval_prompt(subject: &str, body: &str) -> EvalReport {
    let vars = fixture_vars();
    let rendered = render(body, &vars);
    let mut checks = Vec::new();

    // After rendering, the only legal `{{` occurrences are `{{vault:...}}` refs.
    let opens = rendered.matches("{{").count();
    let vaults = rendered.matches("{{vault:").count();
    checks.push(EvalCheck {
        name: "placeholders-resolve".into(),
        ok: opens == vaults,
        detail: format!(
            "{} unresolved placeholder groups",
            opens.saturating_sub(vaults)
        ),
    });

    if subject == t3rnel_power_testing_store::prompts::SUBJECT_CONSTITUTION {
        checks.push(EvalCheck {
            name: "constitution-rules".into(),
            ok: rendered.contains("C1") && rendered.contains("EVIDENCE"),
            detail: "constitution evidence/scope rules present".into(),
        });
    } else {
        checks.push(EvalCheck {
            name: "role-structure".into(),
            ok: rendered.contains("ROLE:") && rendered.contains("DONE WHEN"),
            detail: "role prompt keeps ROLE/PROCEDURE/DONE-WHEN structure".into(),
        });
        let composed = system_prompt_over(
            AgentRole::Actor,
            &["finish"],
            &vars,
            Some(&PromptOverrides {
                constitution: None,
                role_body: Some(body.to_string()),
            }),
        );
        checks.push(EvalCheck {
            name: "output-contract".into(),
            ok: composed.contains("OUTPUT CONTRACT") && composed.contains("AVAILABLE TOOLS"),
            detail: "composed system prompt retains output contract and tool list".into(),
        });
    }

    EvalReport {
        passed: checks.iter().all(|c| c.ok),
        mode: "static".into(),
        checks,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // A model that is not told the date takes its training date for today.
    #[test]
    fn every_prompt_says_what_day_it_is() {
        let before = chrono::Utc::now().format("%Y-%m-%d").to_string();
        let out = system_prompt(AgentRole::Conductor, &[], &fixture_vars());
        let after = chrono::Utc::now().format("%Y-%m-%d").to_string();
        assert!(
            [before, after].iter().any(|day| out.contains(&format!("TODAY'S DATE: {day} (UTC)"))),
            "{out}"
        );
    }

    #[test]
    fn seed_prompts_render_clean() {
        for role in AgentRole::all().iter().copied() {
            let card = crate::roles::role_card(role);
            let out = system_prompt(role, card.tools, &fixture_vars());
            let opens = out.matches("{{").count();
            let vaults = out.matches("{{vault:").count();
            assert_eq!(
                opens,
                vaults,
                "role {} left unresolved placeholders",
                role.as_str()
            );
            assert!(out.contains("OUTPUT CONTRACT"));
            assert!(
                out.contains("C1"),
                "constitution missing for {}",
                role.as_str()
            );
        }
    }

    #[test]
    fn vault_refs_survive_render() {
        let body = "Login with {{vault:persona.customer}} then open {{surface}}.";
        let out = render(body, &fixture_vars());
        assert!(out.contains("{{vault:persona.customer}}"));
        assert!(out.contains("web.consumer"));
    }

    #[test]
    fn lint_rejects_unknown_placeholder() {
        let r = lint_prompt("actor", "ROLE: x\nPROCEDURE\ny\nDONE WHEN z\nuse {{bogus}}");
        assert!(!r.passed);
        assert!(r.issues.iter().any(|i| i.rule == "unknown-placeholder"));
    }

    #[test]
    fn lint_accepts_seed_actor() {
        let r = lint_prompt("actor", role_prompt(AgentRole::Actor));
        assert!(r.passed, "{:?}", r.issues);
    }

    #[test]
    fn eval_seed_role_passes() {
        let r = eval_prompt("actor", role_prompt(AgentRole::Actor));
        assert!(r.passed, "{:?}", r.checks);
    }

    #[test]
    fn overrides_replace_seed_bodies() {
        let vars = fixture_vars();
        let overrides = PromptOverrides {
            constitution: Some("CUSTOM-CONSTITUTION {{project}}".into()),
            role_body: Some("CUSTOM-ROLE {{mission}}".into()),
        };
        let out = system_prompt_over(AgentRole::Actor, &["finish"], &vars, Some(&overrides));
        assert!(out.contains("CUSTOM-CONSTITUTION demo"));
        assert!(out.contains("CUSTOM-ROLE complete checkout"));
        assert!(!out.contains("ROLE: Actor"));
    }
}
