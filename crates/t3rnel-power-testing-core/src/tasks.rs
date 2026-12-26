//! Typed A2A task envelopes and payload definitions.

use crate::enums::*;
use crate::ids::*;
use crate::model::{AssertLayer, JourneyStep};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TaskEnvelope {
    pub kind: TaskKind,
    #[serde(flatten)]
    pub payload: TaskPayload,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TaskKind {
    ExploreSurface,
    IngestDocument,
    ComposeJourney,
    DriveJourney,
    DriveGoal,
    RedriveState,
    WatchContext,
    InspectState,
    FuzzTarget,
    AttackSurface,
    ReproduceFinding,
    AuthorTests,
    SabotageTests,
    ProposeFix,
    ComputeReport,
    MineLessons,
    AskOperator,
    Assist,
    /// Enumerate every testable scenario of one surface before testing them.
    InventoryScenarios,
    /// Test a batch of listed scenarios and record a verdict for each.
    VerifyClaims,
}

impl TaskKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            TaskKind::ExploreSurface => "explore.surface",
            TaskKind::IngestDocument => "ingest.document",
            TaskKind::ComposeJourney => "compose.journey",
            TaskKind::DriveJourney => "drive.journey",
            TaskKind::DriveGoal => "drive.goal",
            TaskKind::RedriveState => "redrive.state",
            TaskKind::WatchContext => "watch.context",
            TaskKind::InspectState => "inspect.state",
            TaskKind::FuzzTarget => "fuzz.target",
            TaskKind::AttackSurface => "attack.surface",
            TaskKind::ReproduceFinding => "reproduce.finding",
            TaskKind::AuthorTests => "author.tests",
            TaskKind::SabotageTests => "sabotage.tests",
            TaskKind::ProposeFix => "propose.fix",
            TaskKind::ComputeReport => "compute.report",
            TaskKind::MineLessons => "mine.lessons",
            TaskKind::AskOperator => "ask.operator",
            TaskKind::Assist => "assist",
            TaskKind::InventoryScenarios => "inventory.scenarios",
            TaskKind::VerifyClaims => "verify.claims",
        }
    }

    /// Parses the wire name (`explore.surface`). The serde spelling (`explore_surface`)
    /// is accepted too: both appear in stored rows and payloads.
    pub fn parse(s: &str) -> Option<Self> {
        let wire = s.replace('_', ".");
        Some(match wire.as_str() {
            "explore.surface" => TaskKind::ExploreSurface,
            "ingest.document" => TaskKind::IngestDocument,
            "compose.journey" => TaskKind::ComposeJourney,
            "drive.journey" => TaskKind::DriveJourney,
            "drive.goal" => TaskKind::DriveGoal,
            "redrive.state" => TaskKind::RedriveState,
            "watch.context" => TaskKind::WatchContext,
            "inspect.state" => TaskKind::InspectState,
            "fuzz.target" => TaskKind::FuzzTarget,
            "attack.surface" => TaskKind::AttackSurface,
            "reproduce.finding" => TaskKind::ReproduceFinding,
            "author.tests" => TaskKind::AuthorTests,
            "sabotage.tests" => TaskKind::SabotageTests,
            "propose.fix" => TaskKind::ProposeFix,
            "compute.report" => TaskKind::ComputeReport,
            "mine.lessons" => TaskKind::MineLessons,
            "ask.operator" => TaskKind::AskOperator,
            "assist" => TaskKind::Assist,
            "inventory.scenarios" => TaskKind::InventoryScenarios,
            "verify.claims" => TaskKind::VerifyClaims,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "task", rename_all = "snake_case")]
pub enum TaskPayload {
    ExploreSurface {
        surface: SurfaceId,
        entry_points: Vec<String>,
        persona: Option<String>,
        locale: Option<String>,
        theme: Option<String>,
        viewport: Option<String>,
        stop_conditions: Vec<String>,
    },
    IngestDocument {
        document_id: DocumentId,
        #[serde(default)]
        doc_type: Option<String>,
        #[serde(default)]
        version: Option<String>,
    },
    ComposeJourney {
        claim_ids: Vec<ClaimId>,
        personas_available: Vec<PersonaId>,
        variants_wanted: Vec<String>,
        #[serde(default)]
        hints: Vec<String>,
    },
    DriveJourney {
        journey_id: JourneyId,
        persona: Option<String>,
        #[serde(default)]
        steps_assigned: Vec<String>,
        context_id: ContextId,
    },
    DriveGoal {
        goal: String,
        constraints: Vec<String>,
        max_steps: u32,
        persona: Option<String>,
        surface: Option<SurfaceId>,
        context_id: ContextId,
    },
    RedriveState {
        state_fingerprint: String,
        theme: Option<String>,
        locale: Option<String>,
        viewport: Option<String>,
        text_scale: Option<f32>,
        observation_ref: Option<String>,
    },
    WatchContext {
        context_id: ContextId,
        #[serde(default)]
        taps: Vec<WitnessTap>,
    },
    InspectState {
        observation_ids: Vec<ObservationId>,
        rubric_version: String,
        #[serde(default)]
        inspector: Option<AgentRole>,
    },
    FuzzTarget {
        target: String,
        classes: Vec<String>,
        budget_requests: u32,
    },
    AttackSurface {
        surface: SurfaceId,
        technique_families: Vec<String>,
        budget_requests: u32,
        env_tag: EnvironmentTag,
        attestation_id: Option<String>,
    },
    ReproduceFinding {
        finding_id: FindingId,
        bundle: Vec<crate::events::ArtefactRef>,
        fresh_context: bool,
    },
    AuthorTests {
        trace_ids: Vec<String>,
        target_framework: EmitterKind,
        #[serde(default)]
        repo_path: Option<String>,
    },
    SabotageTests {
        test_ids: Vec<TestId>,
        mode: String,
    },
    ProposeFix {
        finding_id: FindingId,
        #[serde(default)]
        branch_name: Option<String>,
    },
    ComputeReport {
        run_id: RunId,
        #[serde(default)]
        scope: Option<String>,
    },
    MineLessons {
        run_id: RunId,
        #[serde(default)]
        window_cycles: Option<u32>,
    },
    AskOperator {
        question: String,
        options: Vec<String>,
        blocking: bool,
        #[serde(default)]
        context_refs: Vec<String>,
    },
    Assist {
        request: String,
        #[serde(default)]
        context_refs: Vec<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct WitnessTap {
    pub source: String,
    pub selector: Value,
    pub expect: Value,
    #[serde(default)]
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TaskResult {
    pub summary: String,
    #[serde(default)]
    pub data: Value,
    #[serde(default)]
    pub artefacts: Vec<crate::events::ArtefactRef>,
    #[serde(default)]
    pub event_ids: Vec<EventId>,
    #[serde(default)]
    pub usage: crate::model::Usage,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct OperatorQuestion {
    pub question: String,
    pub options: Vec<String>,
    pub blocking: bool,
    #[serde(default)]
    pub context_refs: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct DriveStepRecord {
    pub step: u32,
    pub action: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observation_id: Option<ObservationId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct DriveResult {
    pub goal_achieved: bool,
    pub steps: Vec<DriveStepRecord>,
    pub final_observation: Option<ObservationId>,
    #[serde(default)]
    pub stuck_events: Vec<String>,
    #[serde(default)]
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct InspectionResult {
    pub observation_id: ObservationId,
    pub findings: Vec<FindingCandidate>,
    #[serde(default)]
    pub metrics: BTreeMap<String, Value>,
    #[serde(default)]
    pub untestable: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FindingCandidate {
    pub title: String,
    pub description: String,
    pub severity: Severity,
    pub check_id: Option<CheckId>,
    #[serde(default)]
    pub evidence_roles: Vec<String>,
    #[serde(default)]
    pub repro: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ComposedJourney {
    pub name: String,
    pub intent: String,
    pub claim_ids: Vec<ClaimId>,
    pub steps: Vec<JourneyStep>,
    pub cleanup: Vec<JourneyStep>,
    pub personas: Vec<PersonaId>,
    pub variants: Vec<String>,
}

pub type StepLayers = Vec<AssertLayer>;
