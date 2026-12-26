//! Projects and scope attestation repository.

use crate::Store;
use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use t3rnel_power_testing_core::*;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct ProjectRow {
    pub id: ProjectId,
    pub name: String,
    pub description: String,
    pub env_tags: Value,
    pub config: Value,
    pub knowledge_pack_version: i64,
    pub baseline_run_id: Option<RunId>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl ProjectRow {
    pub fn config(&self) -> Result<ProjectConfig> {
        Ok(serde_json::from_value(self.config.clone())?)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct ScopeAttestationRow {
    pub id: Uuid,
    pub project_id: ProjectId,
    pub target: String,
    pub method: String,
    pub token_sha512: String,
    pub issued_by: String,
    pub expires_at: DateTime<Utc>,
    pub verified_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProjectConfig {
    #[serde(default)]
    pub surface_kinds: Vec<SurfaceKind>,
    #[serde(default)]
    pub browser_driver: Option<BrowserDriverKind>,
    #[serde(default)]
    pub repo_roots: Vec<String>,
    #[serde(default)]
    pub scope_allow: Vec<String>,
    #[serde(default)]
    pub scope_deny: Vec<String>,
    #[serde(default)]
    pub emitters: Vec<EmitterKind>,
    #[serde(default)]
    pub gate: Option<GateConfig>,
    #[serde(default)]
    pub knowledge_pack: Option<String>,
    #[serde(default)]
    pub defaults: Option<RunDefaults>,
    #[serde(default)]
    pub browser: Option<BrowserPrefs>,
    /// This project's ID in the customer portal; encrypted sync is kept there.
    #[serde(default)]
    pub cloud_project_id: Option<String>,
}

/// Operator-facing browser/session preferences for a project. Translated into
/// `T3RNEL_SESSION_*` env vars when drivers open; absent fields keep engine
/// defaults (env vars / `EngineConfig`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BrowserPrefs {
    /// `extension` drives the signed-in browser via the T3rnel Browser
    /// extension + mcp-session-bridge; `standalone` launches an isolated
    /// browser instance; `auto` lets the bridge decide.
    #[serde(default)]
    pub session_mode: Option<SessionMode>,
    /// Browser choice: `brave`, `chrome`, `chrome-for-testing`, `chromium`,
    /// `firefox`, `edge`, `opera`, `safari`. For `extension` mode this names
    /// the browser hosting the extension; for `standalone` it selects the
    /// binary to launch.
    #[serde(default)]
    pub browser: Option<String>,
    /// `headed` shows the browser window; `headless` runs in background.
    #[serde(default)]
    pub visibility: Option<SessionVisibility>,
    /// `signed_in` uses the extension's logged-in session, `persistent` reuses
    /// a named profile across runs, `incognito` launches a fresh profile that
    /// is not reused.
    #[serde(default)]
    pub profile: Option<SessionProfile>,
    /// Viewport as `"<width>x<height>"`, e.g. `"1280x800"`.
    #[serde(default)]
    pub viewport: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum SessionMode {
    #[default]
    Auto,
    Extension,
    Standalone,
}

impl SessionMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            SessionMode::Auto => "auto",
            SessionMode::Extension => "extension",
            SessionMode::Standalone => "standalone",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum SessionVisibility {
    Headed,
    #[default]
    Headless,
}

impl SessionVisibility {
    pub fn as_str(&self) -> &'static str {
        match self {
            SessionVisibility::Headed => "headed",
            SessionVisibility::Headless => "headless",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum SessionProfile {
    SignedIn,
    #[default]
    Persistent,
    Incognito,
}

impl SessionProfile {
    pub fn as_str(&self) -> &'static str {
        match self {
            SessionProfile::SignedIn => "signed-in",
            SessionProfile::Persistent => "persistent",
            SessionProfile::Incognito => "incognito",
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GateConfig {
    pub max_critical_findings: u32,
    pub max_high_findings: u32,
    #[serde(default)]
    pub required_check_families: Vec<String>,
    pub min_claims_verified_ratio: f32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RunDefaults {
    pub max_cycles: u32,
    pub max_agents: u32,
    pub budget: Option<Budget>,
}

pub async fn create(
    store: &Store,
    name: &str,
    description: &str,
    config: &ProjectConfig,
) -> Result<ProjectRow> {
    let id = ProjectId::new();
    let cfg = serde_json::to_value(config)?;
    let env_tags = serde_json::json!(["local", "staging"]);
    Ok(sqlx::query_as::<_, ProjectRow>(
        r#"INSERT INTO projects (id, name, description, env_tags, config)
           VALUES ($1,$2,$3,$4,$5)
           RETURNING *"#,
    )
    .bind(id)
    .bind(name)
    .bind(description)
    .bind(env_tags)
    .bind(cfg)
    .fetch_one(store.pool())
    .await?)
}

pub async fn get(store: &Store, id: ProjectId) -> Result<Option<ProjectRow>> {
    Ok(sqlx::query_as::<_, ProjectRow>("SELECT * FROM projects WHERE id=$1")
        .bind(id)
        .fetch_optional(store.pool())
        .await?)
}

pub async fn list(store: &Store) -> Result<Vec<ProjectRow>> {
    Ok(
        sqlx::query_as::<_, ProjectRow>("SELECT * FROM projects ORDER BY created_at DESC")
            .fetch_all(store.pool())
            .await?,
    )
}

pub async fn update_config(store: &Store, id: ProjectId, config: &ProjectConfig) -> Result<()> {
    let val = serde_json::to_value(config)?;
    sqlx::query("UPDATE projects SET config=$2, updated_at=now() WHERE id=$1")
        .bind(id)
        .bind(val)
        .execute(store.pool())
        .await?;
    Ok(())
}

pub async fn pin_baseline(
    store: &Store,
    project_id: ProjectId,
    run_id: Option<RunId>,
) -> Result<Option<ProjectRow>> {
    let mut tx = store.pool().begin().await?;
    sqlx::query("UPDATE runs SET is_baseline=false WHERE project_id=$1 AND is_baseline=true")
        .bind(project_id)
        .execute(&mut *tx)
        .await?;

    if let Some(rid) = run_id {
        let res = sqlx::query(
            "UPDATE runs SET is_baseline=true, updated_at=now() WHERE id=$1 AND project_id=$2",
        )
        .bind(rid)
        .bind(project_id)
        .execute(&mut *tx)
        .await?;
        if res.rows_affected() == 0 {
            anyhow::bail!("run {} does not belong to project {}", rid, project_id);
        }
    }

    let updated = sqlx::query_as::<_, ProjectRow>(
        "UPDATE projects SET baseline_run_id=$2, updated_at=now() WHERE id=$1 RETURNING *",
    )
    .bind(project_id)
    .bind(run_id)
    .fetch_optional(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(updated)
}

pub async fn record_scope_attestation(
    store: &Store,
    project_id: ProjectId,
    target: &str,
    method: &str,
    token_sha512: &str,
    issued_by: &str,
    expires_at: DateTime<Utc>,
) -> Result<ScopeAttestationRow> {
    let id = Uuid::now_v7();
    Ok(sqlx::query_as::<_, ScopeAttestationRow>(
        r#"INSERT INTO scope_attestations
             (id, project_id, target, method, token_sha512, issued_by, expires_at)
           VALUES ($1,$2,$3,$4,$5,$6,$7)
           RETURNING *"#,
    )
    .bind(id)
    .bind(project_id)
    .bind(target)
    .bind(method)
    .bind(token_sha512)
    .bind(issued_by)
    .bind(expires_at)
    .fetch_one(store.pool())
    .await?)
}

/// Every unexpired, verified ownership proof for the project (well_known or dns_txt).
pub async fn active_scope_attestations(
    store: &Store,
    project_id: ProjectId,
) -> Result<Vec<ScopeAttestationRow>> {
    Ok(sqlx::query_as::<_, ScopeAttestationRow>(
        r#"SELECT * FROM scope_attestations
           WHERE project_id=$1 AND expires_at > now()
           ORDER BY verified_at DESC"#,
    )
    .bind(project_id)
    .fetch_all(store.pool())
    .await?)
}

pub async fn latest_scope_attestation(
    store: &Store,
    project_id: ProjectId,
    target: &str,
) -> Result<Option<ScopeAttestationRow>> {
    Ok(sqlx::query_as::<_, ScopeAttestationRow>(
        r#"SELECT * FROM scope_attestations
           WHERE project_id=$1 AND target=$2 AND expires_at > now()
           ORDER BY verified_at DESC LIMIT 1"#,
    )
    .bind(project_id)
    .bind(target)
    .fetch_optional(store.pool())
    .await?)
}
