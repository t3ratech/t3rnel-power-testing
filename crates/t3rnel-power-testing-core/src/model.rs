//! Domain entities: claims, findings, observations, surfaces, personas, journeys.

use crate::enums::*;
use crate::events::ArtefactRef;
use crate::ids::*;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// Origin of a claim.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClaimSource {
    Document {
        document_id: DocumentId,
        span_id: String,
        quote: String,
    },
    CodeIndex {
        repo_path: String,
        symbol: String,
    },
    Observation {
        observation_id: ObservationId,
        note: String,
    },
    Operator {
        note: String,
    },
}

/// Testable statement about the system under test.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Claim {
    pub id: ClaimId,
    pub project_id: ProjectId,
    pub text: String,
    pub source: ClaimSource,
    #[serde(default)]
    pub module: Option<String>,
    #[serde(default)]
    pub surfaces: Vec<SurfaceId>,
    pub verdict: ClaimVerdict,
    #[serde(default)]
    pub verdict_reason: Option<String>,
    #[serde(default)]
    pub covered_by: Vec<String>,
    #[serde(default)]
    pub stale: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Claim {
    pub fn new(
        project_id: ProjectId,
        text: impl Into<String>,
        source: ClaimSource,
        module: Option<String>,
        surfaces: Vec<SurfaceId>,
    ) -> Self {
        let text = text.into();
        let span = match &source {
            ClaimSource::Document { span_id, .. } => span_id.as_str(),
            ClaimSource::CodeIndex { symbol, .. } => symbol.as_str(),
            ClaimSource::Observation { observation_id, .. } => {
                let now = Utc::now();
                return Self {
                    id: Self::stable_id(project_id, &text, &observation_id.to_string()),
                    project_id,
                    text,
                    source,
                    module,
                    surfaces,
                    verdict: ClaimVerdict::NotYetTested,
                    verdict_reason: None,
                    covered_by: Vec::new(),
                    stale: false,
                    created_at: now,
                    updated_at: now,
                };
            }
            ClaimSource::Operator { note } => note.as_str(),
        };
        let now = Utc::now();
        Self {
            id: Self::stable_id(project_id, &text, span),
            project_id,
            text,
            source,
            module,
            surfaces,
            verdict: ClaimVerdict::NotYetTested,
            verdict_reason: None,
            covered_by: Vec::new(),
            stale: false,
            created_at: now,
            updated_at: now,
        }
    }

    /// Stable UUIDv5-like id derived from project, normalized text, and source span.
    pub fn stable_id(project_id: ProjectId, text: &str, span_id: &str) -> ClaimId {
        use sha2::Digest;
        let norm = normalize_claim_text(text);
        let mut h = sha2::Sha512::new();
        h.update(project_id.to_string().as_bytes());
        h.update(b"|");
        h.update(norm.as_bytes());
        h.update(b"|");
        h.update(span_id.as_bytes());
        let digest = h.finalize();
        let mut b = [0u8; 16];
        b.copy_from_slice(&digest[..16]);
        b[6] = (b[6] & 0x0f) | 0x50;
        b[8] = (b[8] & 0x3f) | 0x80;
        ClaimId::from_uuid(uuid::Uuid::from_bytes(b))
    }
}

pub fn normalize_claim_text(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
        .trim_end_matches(['.', '!', '?', ';', ':'])
        .to_string()
}

/// Candidate or confirmed defect.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Finding {
    pub id: FindingId,
    pub project_id: ProjectId,
    pub run_id: RunId,
    #[serde(default)]
    pub cycle: Option<u32>,
    pub title: String,
    pub description: String,
    pub severity: Severity,
    pub status: FindingStatus,
    pub source: String,
    #[serde(default)]
    pub surface: Option<SurfaceId>,
    #[serde(default)]
    pub state_fingerprint: Option<String>,
    #[serde(default)]
    pub repro: Vec<String>,
    #[serde(default)]
    pub evidence: Vec<ArtefactRef>,
    #[serde(default)]
    pub judge: Option<JudgeVerdict>,
    #[serde(default)]
    pub flake: Option<FlakeInfo>,
    #[serde(default)]
    pub module: Option<String>,
    #[serde(default)]
    pub claim_ids: Vec<ClaimId>,
    #[serde(default)]
    pub owner_hint: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct JudgeVerdict {
    pub reproduced: bool,
    pub confidence: f32,
    pub replay_run_id: Option<RunId>,
    pub notes: String,
    pub judged_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FlakeInfo {
    pub kind: String,
    pub detail: String,
}

/// Build identity captured with observations.
#[derive(Debug, Clone, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct BuildIdentity {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_sha: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_url: Option<String>,
}

/// Deterministic capture of a surface state.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Observation {
    pub id: ObservationId,
    pub run_id: RunId,
    pub surface_id: SurfaceId,
    pub url: String,
    pub state_fingerprint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persona: Option<String>,
    #[serde(default)]
    pub theme: Option<String>,
    #[serde(default)]
    pub locale: Option<String>,
    #[serde(default)]
    pub viewport: Option<String>,
    pub build: BuildIdentity,
    #[serde(default)]
    pub artefacts: Vec<ArtefactRef>,
    #[serde(default)]
    pub summary: ObservationSummary,
    pub captured_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ObservationSummary {
    pub title: Option<String>,
    pub headings: Vec<String>,
    #[serde(default)]
    pub landmark_roles: Vec<String>,
    #[serde(default)]
    pub interactive_count: usize,
    #[serde(default)]
    pub console_errors: usize,
    #[serde(default)]
    pub failed_requests: usize,
    #[serde(default)]
    pub notes: Vec<String>,
}

impl Observation {
    pub fn compute_fingerprint(url: &str, title: &str, headings: &[String], roles: &[String]) -> String {
        use sha2::Digest;
        let mut canonical = String::new();
        if let Ok(u) = url::Url::parse(url) {
            canonical.push_str(u.path());
        } else {
            canonical.push_str(url);
        }
        canonical.push('|');
        canonical.push_str(&title.to_lowercase());
        for h in headings.iter().take(8) {
            canonical.push('|');
            canonical.push_str(&h.to_lowercase());
        }
        let mut sorted_roles: Vec<&String> = roles.iter().collect();
        sorted_roles.sort();
        sorted_roles.dedup();
        for r in sorted_roles {
            canonical.push('|');
            canonical.push_str(r);
        }
        let digest = sha2::Sha512::digest(canonical.as_bytes());
        hex::encode(&digest[..16])
    }
}

/// Surface under test.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Surface {
    pub id: SurfaceId,
    pub project_id: ProjectId,
    pub kind: SurfaceKind,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
    #[serde(default)]
    pub driver: Option<BrowserDriverKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_of: Option<SurfaceId>,
    #[serde(default)]
    pub proxy: bool,
    pub env: EnvironmentTag,
    pub created_at: DateTime<Utc>,
}

/// Node in the surface model: observed UI state.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SurfaceState {
    pub id: StateId,
    pub surface_id: SurfaceId,
    pub fingerprint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url_pattern: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub headings: Vec<String>,
    pub first_seen_run: RunId,
    pub last_seen_run: RunId,
    pub visit_count: u64,
    #[serde(default)]
    pub is_new: bool,
}

/// Transition edge between states.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct StateTransition {
    pub from_fingerprint: String,
    pub to_fingerprint: String,
    pub via: String,
    pub count: u64,
}

/// Test persona binding account, role, and surface credentials.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Persona {
    pub id: PersonaId,
    pub project_id: ProjectId,
    pub name: String,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub surfaces: Vec<SurfaceId>,
    #[serde(default)]
    pub credential_refs: Vec<String>,
    #[serde(default)]
    pub locale: Option<String>,
    #[serde(default)]
    pub theme: Option<String>,
    #[serde(default)]
    pub viewport: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
}

/// Journey step hop kinds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HopKind {
    Ui {
        surface: SurfaceId,
        persona: Option<String>,
        goal: String,
        #[serde(default)]
        max_steps: Option<u32>,
    },
    Api {
        method: String,
        path: String,
        #[serde(default)]
        body: Option<Value>,
        #[serde(default)]
        persona: Option<String>,
        #[serde(default)]
        headers: BTreeMap<String, String>,
    },
    DbAssert {
        probe: String,
        assertion: Value,
    },
    LogAssert {
        probe: String,
        pattern: String,
        #[serde(default)]
        expect_count: Option<u32>,
    },
    EventAssert {
        event_kind: String,
        #[serde(default)]
        min_count: Option<u32>,
    },
    MailAssert {
        persona: String,
        #[serde(default)]
        subject_contains: Option<String>,
        #[serde(default)]
        link_contains: Option<String>,
    },
    Wait {
        #[serde(flatten)]
        condition: WaitCondition,
    },
    Check {
        check_ids: Vec<CheckId>,
    },
    Fork {
        journeys: Vec<String>,
    },
    Cleanup {
        action: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "on", rename_all = "snake_case")]
pub enum WaitCondition {
    Step { step_id: String },
    Element { description: String, timeout_ms: u64 },
    Event { kind: EventKind, timeout_ms: u64 },
    Witness { probe: String, assertion: Value, timeout_ms: u64 },
    Duration { ms: u64 },
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct JourneyStep {
    pub id: String,
    #[serde(flatten)]
    pub hop: HopKind,
    #[serde(default)]
    pub assert_layers: Vec<AssertLayer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AssertLayer {
    Ui,
    Api,
    Db,
    Logs,
    Events,
    SiblingSurface,
    Comms,
    Persistence,
    Sibling,
    Fanout,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Journey {
    pub id: JourneyId,
    pub project_id: ProjectId,
    pub name: String,
    #[serde(default)]
    pub claim_ids: Vec<ClaimId>,
    #[serde(default)]
    pub personas: Vec<PersonaId>,
    pub steps: Vec<JourneyStep>,
    #[serde(default = "default_variant")]
    pub variant: String,
    #[serde(default)]
    pub repeat: u32,
    #[serde(default)]
    pub cleanup: Vec<JourneyStep>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intent: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

fn default_variant() -> String {
    "happy".into()
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct VerifiedTrace {
    pub journey_id: Option<JourneyId>,
    pub run_id: RunId,
    pub context_id: ContextId,
    pub steps: Vec<TraceStep>,
    pub observations: Vec<ObservationId>,
    pub seq_range: (i64, i64),
    pub verified: bool,
    #[serde(default)]
    pub failure: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TraceStep {
    pub step_id: String,
    pub hop: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observation_id: Option<ObservationId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Budget {
    #[serde(default)]
    pub max_tokens: u64,
    #[serde(default)]
    pub max_requests: u32,
    #[serde(default)]
    pub max_duration_secs: u64,
    #[serde(default)]
    pub max_cost_usd: f64,
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            max_tokens: 2_000_000,
            max_requests: 20_000,
            max_duration_secs: 4 * 3600,
            max_cost_usd: 25.0,
        }
    }
}

impl Budget {
    pub fn unlimited() -> Self {
        Self {
            max_tokens: u64::MAX,
            max_requests: u32::MAX,
            max_duration_secs: u64::MAX,
            max_cost_usd: f64::MAX,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Usage {
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub requests: u32,
    pub cost_usd: f64,
    pub started_at: Option<DateTime<Utc>>,
}

impl Usage {
    pub fn elapsed_secs(&self) -> u64 {
        self.started_at
            .map(|t| (Utc::now() - t).num_seconds().max(0) as u64)
            .unwrap_or(0)
    }

    pub fn exceeded(&self, b: &Budget) -> Option<&'static str> {
        if self.tokens_in + self.tokens_out > b.max_tokens {
            return Some("tokens");
        }
        if self.requests > b.max_requests {
            return Some("requests");
        }
        if self.elapsed_secs() > b.max_duration_secs {
            return Some("duration");
        }
        if self.cost_usd > b.max_cost_usd {
            return Some("cost");
        }
        None
    }
}
