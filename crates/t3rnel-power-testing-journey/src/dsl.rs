//! Journey DSL parser: markdown with YAML front matter to typed `Journey`.

use anyhow::{Context, Result};
use serde::Deserialize;
use t3rnel_power_testing_core::*;

#[derive(Debug, Deserialize)]
struct RawJourney {
    name: String,
    #[serde(default)]
    claims: Vec<String>,
    #[serde(default)]
    personas: Vec<String>,
    #[serde(default = "default_variant")]
    variant: String,
    #[serde(default = "default_repeat")]
    repeat: u32,
    #[serde(default)]
    intent: Option<String>,
    #[serde(default)]
    steps: Vec<RawStep>,
    #[serde(default)]
    cleanup: Vec<RawStep>,
}

fn default_variant() -> String {
    "happy".into()
}

fn default_repeat() -> u32 {
    1
}

#[derive(Debug, Deserialize)]
struct RawStep {
    id: String,
    #[serde(default)]
    ui: Option<RawUi>,
    #[serde(default)]
    api: Option<RawApi>,
    #[serde(default)]
    db_assert: Option<RawProbe>,
    #[serde(default)]
    log_assert: Option<RawLogProbe>,
    #[serde(default)]
    event_assert: Option<RawEvent>,
    #[serde(default)]
    mail_assert: Option<RawMail>,
    #[serde(default)]
    wait: Option<RawWait>,
    #[serde(default)]
    check: Option<RawCheck>,
    #[serde(default)]
    fork: Option<RawFork>,
    #[serde(default)]
    cleanup: Option<RawCleanup>,
    #[serde(default)]
    assert: Vec<String>,
    #[serde(default)]
    note: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawUi {
    surface: String,
    goal: String,
    #[serde(default)]
    persona: Option<String>,
    #[serde(default)]
    max_steps: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct RawApi {
    method: String,
    path: String,
    #[serde(default)]
    body: Option<serde_json::Value>,
    #[serde(default)]
    persona: Option<String>,
    #[serde(default)]
    headers: std::collections::BTreeMap<String, String>,
}

#[derive(Debug, Deserialize)]
struct RawProbe {
    probe: String,
    assertion: serde_json::Value,
}

#[derive(Debug, Deserialize)]
struct RawLogProbe {
    probe: String,
    #[serde(default)]
    pattern: Option<String>,
    #[serde(default)]
    assertion: Option<serde_json::Value>,
    #[serde(default)]
    expect_count: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct RawEvent {
    kind: String,
    #[serde(default)]
    min_count: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct RawMail {
    persona: String,
    #[serde(default)]
    subject_contains: Option<String>,
    #[serde(default)]
    link_contains: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum RawWait {
    Element {
        element: String,
        #[serde(default = "default_timeout")]
        timeout_ms: u64,
    },
    Step {
        step: String,
        #[serde(default = "default_timeout")]
        timeout_ms: u64,
    },
    Event {
        kind: String,
        #[serde(default = "default_timeout")]
        timeout_ms: u64,
    },
    Witness {
        probe: String,
        assertion: serde_json::Value,
        #[serde(default = "default_timeout")]
        timeout_ms: u64,
    },
    Duration {
        ms: u64,
    },
}

fn default_timeout() -> u64 {
    30_000
}

#[derive(Debug, Deserialize)]
struct RawCheck {
    ids: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct RawFork {
    journeys: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct RawCleanup {
    action: String,
}

/// Parse a markdown/YAML journey definition into an unresolved `JourneyAst`.
pub fn parse(src: &str) -> Result<JourneyAst> {
    let yaml_text = extract_yaml(src);
    let raw: RawJourney = serde_yaml::from_str(&yaml_text).context("journey YAML parse failed")?;

    let steps = raw.steps.iter().map(raw_to_step).collect::<Result<Vec<_>>>()?;
    let cleanup = raw.cleanup.iter().map(raw_to_step).collect::<Result<Vec<_>>>()?;

    Ok(JourneyAst {
        name: raw.name,
        claim_ids: raw.claims.iter().filter_map(|c| ClaimId::parse(c).ok()).collect(),
        persona_names: raw.personas,
        variant: raw.variant,
        repeat: raw.repeat,
        intent: raw.intent,
        steps,
        cleanup,
    })
}

/// Unresolved journey AST produced by [`parse`].
#[derive(Debug, Clone)]
pub struct JourneyAst {
    pub name: String,
    pub claim_ids: Vec<ClaimId>,
    pub persona_names: Vec<String>,
    pub variant: String,
    pub repeat: u32,
    pub intent: Option<String>,
    pub steps: Vec<JourneyStepAst>,
    pub cleanup: Vec<JourneyStepAst>,
}

#[derive(Debug, Clone)]
pub struct JourneyStepAst {
    pub id: String,
    pub hop: HopKindAst,
    pub assert_layers: Vec<AssertLayer>,
    pub note: Option<String>,
}

#[derive(Debug, Clone)]
pub enum HopKindAst {
    Ui {
        surface: String,
        persona: Option<String>,
        goal: String,
        max_steps: Option<u32>,
    },
    Api {
        method: String,
        path: String,
        body: Option<serde_json::Value>,
        persona: Option<String>,
        headers: std::collections::BTreeMap<String, String>,
    },
    DbAssert {
        probe: String,
        assertion: serde_json::Value,
    },
    LogAssert {
        probe: String,
        pattern: String,
        expect_count: Option<u32>,
    },
    EventAssert {
        event_kind: String,
        min_count: Option<u32>,
    },
    MailAssert {
        persona: String,
        subject_contains: Option<String>,
        link_contains: Option<String>,
    },
    Wait {
        condition: WaitConditionAst,
    },
    Check {
        check_ids: Vec<String>,
    },
    Fork {
        journeys: Vec<String>,
    },
    Cleanup {
        action: String,
    },
}

#[derive(Debug, Clone)]
pub enum WaitConditionAst {
    Step { step_id: String, timeout_ms: u64 },
    Element { description: String, timeout_ms: u64 },
    Event { kind: String, timeout_ms: u64 },
    Witness { probe: String, assertion: serde_json::Value, timeout_ms: u64 },
    Duration { ms: u64 },
}

fn extract_yaml(src: &str) -> String {
    if let Some(rest) = src.strip_prefix("---\n") {
        if let Some(end) = rest.find("\n---") {
            return rest[..end].to_string();
        }
    }
    src.to_string()
}

fn raw_to_step(r: &RawStep) -> Result<JourneyStepAst> {
    let hop = if let Some(ui) = &r.ui {
        HopKindAst::Ui {
            surface: ui.surface.clone(),
            persona: ui.persona.clone(),
            goal: ui.goal.clone(),
            max_steps: ui.max_steps,
        }
    } else if let Some(api) = &r.api {
        HopKindAst::Api {
            method: api.method.clone(),
            path: api.path.clone(),
            body: api.body.clone(),
            persona: api.persona.clone(),
            headers: api.headers.clone(),
        }
    } else if let Some(p) = &r.db_assert {
        HopKindAst::DbAssert {
            probe: p.probe.clone(),
            assertion: p.assertion.clone(),
        }
    } else if let Some(p) = &r.log_assert {
        let pattern = p
            .pattern
            .clone()
            .or_else(|| {
                p.assertion.as_ref().map(|v| match v {
                    serde_json::Value::String(s) => s.clone(),
                    other => other.to_string(),
                })
            })
            .unwrap_or_default();
        HopKindAst::LogAssert {
            probe: p.probe.clone(),
            pattern,
            expect_count: p.expect_count,
        }
    } else if let Some(e) = &r.event_assert {
        HopKindAst::EventAssert {
            event_kind: e.kind.clone(),
            min_count: e.min_count,
        }
    } else if let Some(m) = &r.mail_assert {
        HopKindAst::MailAssert {
            persona: m.persona.clone(),
            subject_contains: m.subject_contains.clone(),
            link_contains: m.link_contains.clone(),
        }
    } else if let Some(w) = &r.wait {
        let condition = match w {
            RawWait::Element { element, timeout_ms } => WaitConditionAst::Element {
                description: element.clone(),
                timeout_ms: *timeout_ms,
            },
            RawWait::Step { step, timeout_ms } => WaitConditionAst::Step {
                step_id: step.clone(),
                timeout_ms: *timeout_ms,
            },
            RawWait::Event { kind, timeout_ms } => WaitConditionAst::Event {
                kind: kind.clone(),
                timeout_ms: *timeout_ms,
            },
            RawWait::Witness { probe, assertion, timeout_ms } => WaitConditionAst::Witness {
                probe: probe.clone(),
                assertion: assertion.clone(),
                timeout_ms: *timeout_ms,
            },
            RawWait::Duration { ms } => WaitConditionAst::Duration { ms: *ms },
        };
        HopKindAst::Wait { condition }
    } else if let Some(c) = &r.check {
        HopKindAst::Check {
            check_ids: c.ids.clone(),
        }
    } else if let Some(f) = &r.fork {
        HopKindAst::Fork {
            journeys: f.journeys.clone(),
        }
    } else if let Some(c) = &r.cleanup {
        HopKindAst::Cleanup {
            action: c.action.clone(),
        }
    } else {
        anyhow::bail!("step '{}' has no recognized hop", r.id);
    };

    Ok(JourneyStepAst {
        id: r.id.clone(),
        hop,
        assert_layers: r
            .assert
            .iter()
            .filter_map(|a| serde_json::from_value::<AssertLayer>(serde_json::Value::String(a.clone())).ok())
            .collect(),
        note: r.note.clone(),
    })
}

/// Resolve surface and persona names into IDs and build a canonical `Journey`.
pub fn compile(
    ast: &JourneyAst,
    project_id: ProjectId,
    surfaces: &dyn SurfaceResolver,
    personas: &dyn PersonaResolver,
) -> Result<Journey> {
    let mut steps = Vec::new();
    for s in &ast.steps {
        steps.push(resolve_step(s, surfaces, personas)?);
    }
    let mut cleanup = Vec::new();
    for s in &ast.cleanup {
        cleanup.push(resolve_step(s, surfaces, personas)?);
    }
    Ok(Journey {
        id: JourneyId::new(),
        project_id,
        name: ast.name.clone(),
        claim_ids: ast.claim_ids.clone(),
        personas: personas.resolve_all(&ast.persona_names)?,
        steps,
        variant: ast.variant.clone(),
        repeat: ast.repeat,
        cleanup,
        intent: ast.intent.clone(),
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
    })
}

fn resolve_step(
    s: &JourneyStepAst,
    surfaces: &dyn SurfaceResolver,
    personas: &dyn PersonaResolver,
) -> Result<JourneyStep> {
    let hop = match &s.hop {
        HopKindAst::Ui {
            surface,
            persona,
            goal,
            max_steps,
        } => HopKind::Ui {
            surface: surfaces.resolve(surface)?,
            persona: persona.clone(),
            goal: goal.clone(),
            max_steps: *max_steps,
        },
        HopKindAst::Api {
            method,
            path,
            body,
            persona,
            headers,
        } => HopKind::Api {
            method: method.clone(),
            path: path.clone(),
            body: body.clone(),
            persona: persona.clone(),
            headers: headers.clone(),
        },
        HopKindAst::DbAssert { probe, assertion } => HopKind::DbAssert {
            probe: probe.clone(),
            assertion: assertion.clone(),
        },
        HopKindAst::LogAssert {
            probe,
            pattern,
            expect_count,
        } => HopKind::LogAssert {
            probe: probe.clone(),
            pattern: pattern.clone(),
            expect_count: *expect_count,
        },
        HopKindAst::EventAssert { event_kind, min_count } => HopKind::EventAssert {
            event_kind: event_kind.clone(),
            min_count: *min_count,
        },
        HopKindAst::MailAssert {
            persona,
            subject_contains,
            link_contains,
        } => HopKind::MailAssert {
            persona: persona.clone(),
            subject_contains: subject_contains.clone(),
            link_contains: link_contains.clone(),
        },
        HopKindAst::Wait { condition } => {
            let c = match condition {
                WaitConditionAst::Step { step_id, .. } => WaitCondition::Step {
                    step_id: step_id.clone(),
                },
                WaitConditionAst::Element {
                    description,
                    timeout_ms,
                } => WaitCondition::Element {
                    description: description.clone(),
                    timeout_ms: *timeout_ms,
                },
                WaitConditionAst::Event { kind, timeout_ms } => {
                    let ek: EventKind = serde_json::from_value(serde_json::Value::String(kind.clone()))
                        .unwrap_or(EventKind::Other(kind.clone()));
                    WaitCondition::Event {
                        kind: ek,
                        timeout_ms: *timeout_ms,
                    }
                }
                WaitConditionAst::Witness {
                    probe,
                    assertion,
                    timeout_ms,
                } => WaitCondition::Witness {
                    probe: probe.clone(),
                    assertion: assertion.clone(),
                    timeout_ms: *timeout_ms,
                },
                WaitConditionAst::Duration { ms } => WaitCondition::Duration { ms: *ms },
            };
            HopKind::Wait { condition: c }
        }
        HopKindAst::Check { check_ids } => HopKind::Check {
            check_ids: check_ids.iter().map(CheckId::new).collect(),
        },
        HopKindAst::Fork { journeys } => HopKind::Fork {
            journeys: journeys.clone(),
        },
        HopKindAst::Cleanup { action } => HopKind::Cleanup {
            action: action.clone(),
        },
    };
    let _ = personas;
    Ok(JourneyStep {
        id: s.id.clone(),
        hop,
        assert_layers: s.assert_layers.clone(),
        note: s.note.clone(),
    })
}

pub trait SurfaceResolver {
    fn resolve(&self, name_or_kind: &str) -> Result<SurfaceId>;
}

pub trait PersonaResolver {
    fn resolve_all(&self, names: &[String]) -> Result<Vec<PersonaId>>;
}
