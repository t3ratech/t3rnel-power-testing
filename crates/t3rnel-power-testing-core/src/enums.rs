//! Closed domain vocabularies for typed blackboard events, claims, and findings.

use serde::{Deserialize, Serialize};

/// How a person or program reaches the system under test.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SurfaceKind {
    WebConsumer,
    WebProvider,
    WebAdmin,
    WebPublic,
    AndroidConsumer,
    AndroidProvider,
    IosConsumer,
    IosProvider,
    ApiRest,
    ApiGraphql,
    Mcp,
    ChannelWhatsapp,
    ChannelTelegram,
    ChannelEmail,
    AgentFiles,
    Other(String),
}

impl SurfaceKind {
    pub fn as_str(&self) -> &str {
        match self {
            SurfaceKind::WebConsumer => "web.consumer",
            SurfaceKind::WebProvider => "web.provider",
            SurfaceKind::WebAdmin => "web.admin",
            SurfaceKind::WebPublic => "web.public",
            SurfaceKind::AndroidConsumer => "android.consumer",
            SurfaceKind::AndroidProvider => "android.provider",
            SurfaceKind::IosConsumer => "ios.consumer",
            SurfaceKind::IosProvider => "ios.provider",
            SurfaceKind::ApiRest => "api.rest",
            SurfaceKind::ApiGraphql => "api.graphql",
            SurfaceKind::Mcp => "mcp",
            SurfaceKind::ChannelWhatsapp => "channel.whatsapp",
            SurfaceKind::ChannelTelegram => "channel.telegram",
            SurfaceKind::ChannelEmail => "channel.email",
            SurfaceKind::AgentFiles => "agent.files",
            SurfaceKind::Other(s) => s.as_str(),
        }
    }

    pub fn is_web(&self) -> bool {
        matches!(
            self,
            SurfaceKind::WebConsumer
                | SurfaceKind::WebProvider
                | SurfaceKind::WebAdmin
                | SurfaceKind::WebPublic
                | SurfaceKind::Other(_)
        )
    }

    pub fn is_mobile(&self) -> bool {
        matches!(
            self,
            SurfaceKind::AndroidConsumer
                | SurfaceKind::AndroidProvider
                | SurfaceKind::IosConsumer
                | SurfaceKind::IosProvider
        )
    }
}

/// Environment tag gating allowed action classes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum EnvironmentTag {
    Local,
    Staging,
    Production,
}

impl EnvironmentTag {
    pub fn as_str(&self) -> &'static str {
        match self {
            EnvironmentTag::Local => "local",
            EnvironmentTag::Staging => "staging",
            EnvironmentTag::Production => "production",
        }
    }
}

/// Action classes enforced by the policy gateway.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ActionClass {
    Read,
    WriteSafe,
    Write,
    Destructive,
    Hostile,
}

impl ActionClass {
    /// Whether this class may run against `env`. Production allows only
    /// explicitly allowlisted idempotent actions checked by the gateway.
    pub fn allowed_on(&self, env: EnvironmentTag) -> bool {
        match (self, env) {
            (_, EnvironmentTag::Production) => {
                matches!(self, ActionClass::Read | ActionClass::WriteSafe)
            }
            (_, EnvironmentTag::Staging | EnvironmentTag::Local) => true,
        }
    }
}

/// Run lifecycle state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum RunState {
    Draft,
    Preflight,
    Mapping,
    Running,
    Saturating,
    Gated,
    Stopped,
    Failed,
    Paused,
}

impl RunState {
    pub fn as_str(&self) -> &'static str {
        match self {
            RunState::Draft => "draft",
            RunState::Preflight => "preflight",
            RunState::Mapping => "mapping",
            RunState::Running => "running",
            RunState::Saturating => "saturating",
            RunState::Gated => "gated",
            RunState::Stopped => "stopped",
            RunState::Failed => "failed",
            RunState::Paused => "paused",
        }
    }
}

/// A2A task states.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum TaskState {
    Submitted,
    Working,
    InputRequired,
    AuthRequired,
    Completed,
    Failed,
    Canceled,
    Rejected,
}

/// Agent roles in the orchestration roster.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum AgentRole {
    Conductor,
    Archivist,
    Cartographer,
    Composer,
    Actor,
    Witness,
    UxInspector,
    PresentationInspector,
    AccessibilityInspector,
    ContentLocaleInspector,
    InputFuzzer,
    DiscoverabilityInspector,
    LegalConsentInspector,
    ProtocolInspector,
    ResilienceInspector,
    RedTeam,
    Judge,
    Scribe,
    Saboteur,
    Mender,
    Reporter,
    Lorekeeper,
}

impl AgentRole {
    pub fn as_str(&self) -> &'static str {
        match self {
            AgentRole::Conductor => "conductor",
            AgentRole::Archivist => "archivist",
            AgentRole::Cartographer => "cartographer",
            AgentRole::Composer => "composer",
            AgentRole::Actor => "actor",
            AgentRole::Witness => "witness",
            AgentRole::UxInspector => "ux-inspector",
            AgentRole::PresentationInspector => "presentation-inspector",
            AgentRole::AccessibilityInspector => "accessibility-inspector",
            AgentRole::ContentLocaleInspector => "content-locale-inspector",
            AgentRole::InputFuzzer => "input-fuzzer",
            AgentRole::DiscoverabilityInspector => "discoverability-inspector",
            AgentRole::LegalConsentInspector => "legal-consent-inspector",
            AgentRole::ProtocolInspector => "protocol-inspector",
            AgentRole::ResilienceInspector => "resilience-inspector",
            AgentRole::RedTeam => "red-team",
            AgentRole::Judge => "judge",
            AgentRole::Scribe => "scribe",
            AgentRole::Saboteur => "saboteur",
            AgentRole::Mender => "mender",
            AgentRole::Reporter => "reporter",
            AgentRole::Lorekeeper => "lorekeeper",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::all().iter().copied().find(|r| r.as_str() == s)
    }

    pub fn all() -> &'static [AgentRole] {
        &[
            AgentRole::Conductor,
            AgentRole::Archivist,
            AgentRole::Cartographer,
            AgentRole::Composer,
            AgentRole::Actor,
            AgentRole::Witness,
            AgentRole::UxInspector,
            AgentRole::PresentationInspector,
            AgentRole::AccessibilityInspector,
            AgentRole::ContentLocaleInspector,
            AgentRole::InputFuzzer,
            AgentRole::DiscoverabilityInspector,
            AgentRole::LegalConsentInspector,
            AgentRole::ProtocolInspector,
            AgentRole::ResilienceInspector,
            AgentRole::RedTeam,
            AgentRole::Judge,
            AgentRole::Scribe,
            AgentRole::Saboteur,
            AgentRole::Mender,
            AgentRole::Reporter,
            AgentRole::Lorekeeper,
        ]
    }

    pub fn model_tier(&self) -> ModelTier {
        match self {
            AgentRole::Conductor
            | AgentRole::Archivist
            | AgentRole::Composer
            | AgentRole::Judge
            | AgentRole::Scribe
            | AgentRole::Saboteur
            | AgentRole::Mender
            | AgentRole::Lorekeeper => ModelTier::Reasoning,
            AgentRole::UxInspector
            | AgentRole::PresentationInspector
            | AgentRole::ContentLocaleInspector
            | AgentRole::LegalConsentInspector
            | AgentRole::RedTeam
            | AgentRole::ProtocolInspector => ModelTier::VisionReasoning,
            _ => ModelTier::Fast,
        }
    }

    pub fn is_field_actor(&self) -> bool {
        matches!(self, AgentRole::Actor | AgentRole::Witness)
    }
}

/// Model routing tiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum ModelTier {
    Fast,
    Reasoning,
    VisionReasoning,
}

/// Claim verification verdicts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum ClaimVerdict {
    Verified,
    Violated,
    Untestable,
    NotYetTested,
}

impl ClaimVerdict {
    pub fn as_str(&self) -> &'static str {
        match self {
            ClaimVerdict::Verified => "verified",
            ClaimVerdict::Violated => "violated",
            ClaimVerdict::Untestable => "untestable",
            ClaimVerdict::NotYetTested => "not_yet_tested",
        }
    }
}

/// Readiness gate verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum GateVerdict {
    Pass,
    Fail,
}

impl GateVerdict {
    pub fn as_str(&self) -> &'static str {
        match self {
            GateVerdict::Pass => "pass",
            GateVerdict::Fail => "fail",
        }
    }
}

/// Finding lifecycle status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum FindingStatus {
    Candidate,
    Reproduced,
    Confirmed,
    Rejected,
    Flaky,
    Fixed,
    Waived,
    Duplicate,
}

impl FindingStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            FindingStatus::Candidate => "candidate",
            FindingStatus::Reproduced => "reproduced",
            FindingStatus::Confirmed => "confirmed",
            FindingStatus::Rejected => "rejected",
            FindingStatus::Flaky => "flaky",
            FindingStatus::Fixed => "fixed",
            FindingStatus::Waived => "waived",
            FindingStatus::Duplicate => "duplicate",
        }
    }
}

/// Defect severity.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema, PartialOrd, Ord,
)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Low = 0,
    Medium = 1,
    High = 2,
    Critical = 3,
}

impl Severity {
    pub fn as_str(&self) -> &'static str {
        match self {
            Severity::Low => "low",
            Severity::Medium => "medium",
            Severity::High => "high",
            Severity::Critical => "critical",
        }
    }

    pub fn blocks_gate(&self) -> bool {
        matches!(self, Severity::Critical | Severity::High)
    }
}

/// Check identifier (`FAMILY-AREA-NNN`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
pub struct CheckId(pub String);

impl CheckId {
    pub fn new(s: impl Into<String>) -> Self {
        Self(s.into())
    }

    pub fn family(&self) -> &str {
        self.0.split('-').next().unwrap_or("")
    }
}

/// Deterministic-vs-judgement split marker carried on every check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum CheckKind {
    Deterministic,
    Judgement,
    Hybrid,
}

/// Test emitter targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum EmitterKind {
    Playwright,
    Maestro,
    NativeRunner,
    K6,
    Http,
}

impl EmitterKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            EmitterKind::Playwright => "playwright",
            EmitterKind::Maestro => "maestro",
            EmitterKind::NativeRunner => "native-runner",
            EmitterKind::K6 => "k6",
            EmitterKind::Http => "http",
        }
    }
}

/// Browser driver selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema, Default)]
#[serde(rename_all = "kebab-case")]
pub enum BrowserDriverKind {
    /// T3rnel Browser extension + mcp-session-bridge.
    #[default]
    T3rnel,
    /// Playwright MCP server.
    PlaywrightMcp,
    /// Chrome DevTools Protocol WebSocket/HTTP.
    Cdp,
    /// Flutter Web (CanvasKit/Skia) with automatic semantics-tree activation.
    FlutterWeb,
}

impl BrowserDriverKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            BrowserDriverKind::T3rnel => "t3rnel",
            BrowserDriverKind::PlaywrightMcp => "playwright-mcp",
            BrowserDriverKind::Cdp => "cdp",
            BrowserDriverKind::FlutterWeb => "flutter-web",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "t3rnel" => Self::T3rnel,
            "playwright-mcp" | "playwright_mcp" => Self::PlaywrightMcp,
            "cdp" => Self::Cdp,
            "flutter-web" | "flutter_web" => Self::FlutterWeb,
            _ => return None,
        })
    }
}

/// Device driver selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema, Default)]
#[serde(rename_all = "kebab-case")]
pub enum DeviceDriverKind {
    /// Deterministic adb control.
    #[default]
    Adb,
    /// Artemis MCP goal-driven vision agent paired with adb.
    Artemis,
    /// adb only.
    AdbOnly,
}

impl DeviceDriverKind {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "adb" => Self::Adb,
            "artemis" => Self::Artemis,
            "adb-only" | "adb_only" => Self::AdbOnly,
            _ => return None,
        })
    }
}

/// Hosting tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum HostTier {
    Tier0,
    Tier1,
    Tier2,
}

impl HostTier {
    /// Stable lowercase name, matching the serde representation.
    pub fn as_str(&self) -> &'static str {
        match self {
            HostTier::Tier0 => "tier0",
            HostTier::Tier1 => "tier1",
            HostTier::Tier2 => "tier2",
        }
    }
}

/// Event kinds on the blackboard.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    RunStarted,
    RunPaused,
    RunResumed,
    RunStopped,
    RunFailed,
    CycleStarted,
    CycleCompleted,
    TaskSubmitted,
    TaskWorking,
    TaskCompleted,
    TaskFailed,
    TaskInputRequired,
    TaskCanceled,
    MessageSent,
    ObservationCaptured,
    StateChanged,
    SurfaceStateNew,
    SurfaceStateChanged,
    FindingCandidate,
    FindingConfirmed,
    FindingRejected,
    FindingFlaky,
    ClaimVerdict,
    CheckResult,
    TestAuthored,
    TestSabotageResult,
    TestCommitted,
    LessonProposed,
    LessonApproved,
    KnowledgeProposed,
    LeaseAcquired,
    LeaseReleased,
    LeaseExpired,
    BudgetExceeded,
    SecretLeakDetected,
    ScopeViolation,
    InjectionSuspected,
    GateEvaluated,
    SaturationReached,
    OperatorQuestion,
    OperatorAnswer,
    OperatorSteer,
    AgentNote,
    Other(String),
}

impl EventKind {
    pub fn as_str(&self) -> &str {
        match self {
            EventKind::RunStarted => "run_started",
            EventKind::RunPaused => "run_paused",
            EventKind::RunResumed => "run_resumed",
            EventKind::RunStopped => "run_stopped",
            EventKind::RunFailed => "run_failed",
            EventKind::CycleStarted => "cycle_started",
            EventKind::CycleCompleted => "cycle_completed",
            EventKind::TaskSubmitted => "task_submitted",
            EventKind::TaskWorking => "task_working",
            EventKind::TaskCompleted => "task_completed",
            EventKind::TaskFailed => "task_failed",
            EventKind::TaskInputRequired => "task_input_required",
            EventKind::TaskCanceled => "task_canceled",
            EventKind::MessageSent => "message_sent",
            EventKind::ObservationCaptured => "observation_captured",
            EventKind::StateChanged => "state_changed",
            EventKind::SurfaceStateNew => "surface_state_new",
            EventKind::SurfaceStateChanged => "surface_state_changed",
            EventKind::FindingCandidate => "finding_candidate",
            EventKind::FindingConfirmed => "finding_confirmed",
            EventKind::FindingRejected => "finding_rejected",
            EventKind::FindingFlaky => "finding_flaky",
            EventKind::ClaimVerdict => "claim_verdict",
            EventKind::CheckResult => "check_result",
            EventKind::TestAuthored => "test_authored",
            EventKind::TestSabotageResult => "test_sabotage_result",
            EventKind::TestCommitted => "test_committed",
            EventKind::LessonProposed => "lesson_proposed",
            EventKind::LessonApproved => "lesson_approved",
            EventKind::KnowledgeProposed => "knowledge_proposed",
            EventKind::LeaseAcquired => "lease_acquired",
            EventKind::LeaseReleased => "lease_released",
            EventKind::LeaseExpired => "lease_expired",
            EventKind::BudgetExceeded => "budget_exceeded",
            EventKind::SecretLeakDetected => "secret_leak_detected",
            EventKind::ScopeViolation => "scope_violation",
            EventKind::InjectionSuspected => "injection_suspected",
            EventKind::GateEvaluated => "gate_evaluated",
            EventKind::SaturationReached => "saturation_reached",
            EventKind::OperatorQuestion => "operator_question",
            EventKind::OperatorAnswer => "operator_answer",
            EventKind::OperatorSteer => "operator_steer",
            EventKind::AgentNote => "agent_note",
            EventKind::Other(s) => s.as_str(),
        }
    }
}

impl RunState {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "draft" => Self::Draft,
            "preflight" => Self::Preflight,
            "mapping" => Self::Mapping,
            "running" => Self::Running,
            "saturating" => Self::Saturating,
            "gated" => Self::Gated,
            "stopped" => Self::Stopped,
            "failed" => Self::Failed,
            "paused" => Self::Paused,
            _ => return None,
        })
    }
}

impl ClaimVerdict {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "verified" => Self::Verified,
            "violated" => Self::Violated,
            "untestable" => Self::Untestable,
            "not_yet_tested" | "not-yet-tested" => Self::NotYetTested,
            _ => return None,
        })
    }
}

impl FindingStatus {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "candidate" => Self::Candidate,
            "reproduced" => Self::Reproduced,
            "confirmed" => Self::Confirmed,
            "rejected" => Self::Rejected,
            "flaky" => Self::Flaky,
            "fixed" => Self::Fixed,
            "waived" => Self::Waived,
            "duplicate" => Self::Duplicate,
            _ => return None,
        })
    }
}

impl Severity {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "low" => Self::Low,
            "medium" => Self::Medium,
            "high" => Self::High,
            "critical" => Self::Critical,
            _ => return None,
        })
    }
}

impl EmitterKind {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "playwright" => Self::Playwright,
            "maestro" => Self::Maestro,
            "native-runner" | "native_runner" => Self::NativeRunner,
            "k6" => Self::K6,
            "http" => Self::Http,
            _ => return None,
        })
    }
}
