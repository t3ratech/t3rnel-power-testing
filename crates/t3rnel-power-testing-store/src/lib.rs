//! PostgreSQL / Neon persistence layer configured via runtime dependency injection.

pub mod agents;
pub mod chat;
pub mod claims;
pub mod contexts;
pub mod events;
pub mod findings;
pub mod gates;
pub mod inbox;
pub mod interposer;
pub mod misc;
pub mod model_outage;
pub mod observations;
pub mod projects;
pub mod prompts;
pub mod runs;
pub mod schedules;
pub mod settings;
pub mod tasks;
pub mod vault;

pub use claims::ClaimRow;
pub use contexts::ContextRow;
pub use events::ChainVerification;
pub use findings::FindingRow;
pub use misc::{
    all_active, get_document_spans, get_journey, get_surface, insert_document_spans,
    insert_knowledge, insert_test, journeys_for_project, list_documents, mark_sabotage,
    personas_for_project, release, search_knowledge, supersede, surfaces_for_project,
    tests_for_project, try_acquire, unread_document_parts, upsert_document, upsert_journey,
    upsert_persona, upsert_surface, ArtefactStore, CompiledTest, DocumentPart, DocumentRow, DocumentSpanRow,
    JourneyRow, KnowledgeEntry, KnowledgeRow, LeaseRow, NewDocumentSpan, PersonaRow, SurfaceRow,
    TestRow,
};
pub use observations::ObservationRow;
pub use projects::{
    BrowserPrefs, GateConfig, ProjectConfig, ProjectRow, RunDefaults, ScopeAttestationRow,
    SessionMode, SessionProfile, SessionVisibility,
};
pub use runs::{NewRun, RunRow};
pub use schedules::{NewSchedule, ScheduleRow};

use anyhow::Context;
use serde::{Deserialize, Serialize};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions, PgSslMode};
use sqlx::PgPool;
use std::str::FromStr;
use t3rnel_power_testing_core::EngineConfig;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("DATABASE_URL is required (Postgres or Neon); in-memory fallback is disabled")]
    MissingDatabaseUrl,
    #[error("unsupported database backend '{0}'; expected auto, neon, or postgres")]
    InvalidBackend(String),
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
    #[error("migration error: {0}")]
    Migration(#[from] sqlx::migrate::MigrateError),
    #[error("serialization error: {0}")]
    Serialization(#[from] serde_json::Error),
    #[error("invalid store input: {0}")]
    InvalidInput(String),
    #[error("{0}")]
    Other(#[from] anyhow::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum DbBackendKind {
    #[default]
    Auto,
    Neon,
    Postgres,
}

impl DbBackendKind {
    pub fn parse(s: &str) -> Result<Self, StoreError> {
        match s.trim().to_ascii_lowercase().as_str() {
            "" | "auto" => Ok(Self::Auto),
            "neon" => Ok(Self::Neon),
            "postgres" | "postgresql" | "pg" => Ok(Self::Postgres),
            other => Err(StoreError::InvalidBackend(other.to_string())),
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Neon => "neon",
            Self::Postgres => "postgres",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DbConfig {
    pub backend: DbBackendKind,
    pub database_url: Option<String>,
    pub unpooled_url: Option<String>,
    pub pooled: Option<bool>,
    pub max_connections: u32,
}

impl Default for DbConfig {
    fn default() -> Self {
        Self::from_env()
    }
}

impl DbConfig {
    pub fn from_env() -> Self {
        let backend = std::env::var("T3PT_DB_BACKEND")
            .ok()
            .and_then(|s| DbBackendKind::parse(&s).ok())
            .unwrap_or(DbBackendKind::Auto);
        let database_url = std::env::var("DATABASE_URL")
            .ok()
            .filter(|s| !s.trim().is_empty());
        let unpooled_url = std::env::var("DATABASE_URL_UNPOOLED")
            .ok()
            .or_else(|| std::env::var("T3PT_DATABASE_URL_UNPOOLED").ok())
            .filter(|s| !s.trim().is_empty());
        let pooled = std::env::var("T3PT_DB_POOLED")
            .ok()
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"));
        let max_connections = std::env::var("T3PT_DB_MAX_CONNS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(16);
        Self {
            backend,
            database_url,
            unpooled_url,
            pooled,
            max_connections,
        }
    }

    pub fn from_engine_config(cfg: &EngineConfig) -> Self {
        let mut out = Self::from_env();
        if let Some(ref url) = cfg.database_url {
            out.database_url = Some(url.clone());
        }
        if let Some(ref url) = cfg.database_unpooled_url {
            out.unpooled_url = Some(url.clone());
        }
        out.max_connections = cfg.db_max_conns;
        out
    }
}

/// Runtime-configured PostgreSQL / Neon handle.
#[derive(Clone)]
pub struct Store {
    pool: PgPool,
    pub kind: DbBackendKind,
    pub pooled: bool,
    artefact_dir: std::path::PathBuf,
}

impl Store {
    /// Connects using `database_url` (or `DATABASE_URL` when empty).
    pub async fn connect(database_url: &str) -> anyhow::Result<Self> {
        let mut cfg = DbConfig::from_env();
        if !database_url.trim().is_empty() {
            cfg.database_url = Some(database_url.to_string());
        }
        Self::connect_with_config(&cfg).await
    }

    /// Connects strictly to PostgreSQL or Neon according to `DbConfig`.
    pub async fn connect_with_config(cfg: &DbConfig) -> anyhow::Result<Self> {
        let url = cfg
            .database_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or(StoreError::MissingDatabaseUrl)?;

        if url.starts_with("memory://") {
            return Err(StoreError::InvalidBackend("memory".into()).into());
        }

        let resolved_kind = match cfg.backend {
            DbBackendKind::Neon => DbBackendKind::Neon,
            DbBackendKind::Postgres => DbBackendKind::Postgres,
            DbBackendKind::Auto => {
                if url.contains("neon.tech") || url.contains("neon.") {
                    DbBackendKind::Neon
                } else {
                    DbBackendKind::Postgres
                }
            }
        };

        let pooled = cfg
            .pooled
            .unwrap_or_else(|| url.contains("-pooler") || url.contains("pgbouncer=true"));

        if let Some(mig_url) = cfg.unpooled_url.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let mig_opts = connect_options(mig_url, resolved_kind, false)?;
            let mig_pool = PgPoolOptions::new()
                .max_connections(2)
                .connect_with(mig_opts)
                .await
                .context("connect unpooled database for migrations")?;
            sqlx::migrate!("./migrations").run(&mig_pool).await?;
            mig_pool.close().await;
        }

        let opts = connect_options(url, resolved_kind, pooled)?;
        let pool = PgPoolOptions::new()
            .max_connections(if pooled {
                cfg.max_connections.clamp(1, 10)
            } else {
                cfg.max_connections.max(1)
            })
            .connect_with(opts)
            .await
            .context("connect postgres/neon pool")?;

        if cfg.unpooled_url.as_deref().map(str::trim).filter(|s| !s.is_empty()).is_none() {
            sqlx::migrate!("./migrations").run(&pool).await?;
        }

        Ok(Self {
            pool,
            kind: resolved_kind,
            pooled,
            artefact_dir: default_artefact_dir(),
        })
    }

    /// Creates a lazy `PgPool` without opening network sockets at construction time.
    /// Every query still hits PostgreSQL and fails if no server is reachable.
    pub fn connect_lazy(database_url: &str) -> anyhow::Result<Self> {
        let url = database_url.trim();
        if url.is_empty() {
            return Err(StoreError::MissingDatabaseUrl.into());
        }
        if url.starts_with("memory://") {
            return Err(StoreError::InvalidBackend("memory".into()).into());
        }
        let kind = if url.contains("neon.tech") || url.contains("neon.") {
            DbBackendKind::Neon
        } else {
            DbBackendKind::Postgres
        };
        let opts = connect_options(url, kind, false)?;
        let pool = PgPoolOptions::new().max_connections(4).connect_lazy_with(opts);
        Ok(Self {
            pool,
            kind,
            pooled: false,
            artefact_dir: default_artefact_dir(),
        })
    }

    pub fn with_artefact_dir(mut self, dir: impl Into<std::path::PathBuf>) -> Self {
        self.artefact_dir = dir.into();
        self
    }

    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    pub fn pg(&self) -> Option<&PgPool> {
        Some(&self.pool)
    }

    pub async fn health(&self) -> anyhow::Result<()> {
        sqlx::query("SELECT 1").execute(&self.pool).await?;
        Ok(())
    }

    pub fn backend_label(&self) -> &'static str {
        self.kind.as_str()
    }

    pub fn artefact_dir(&self) -> std::path::PathBuf {
        self.artefact_dir.clone()
    }

    pub fn artefacts(&self) -> ArtefactStore {
        ArtefactStore::new(self.artefact_dir())
    }

    pub async fn counts(&self) -> anyhow::Result<(i64, i64, i64, i64)> {
        let row: (i64, i64, i64, i64) = sqlx::query_as(
            "SELECT (SELECT count(*) FROM projects), \
                    (SELECT count(*) FROM runs), \
                    (SELECT count(*) FROM findings), \
                    (SELECT count(*) FROM claims)",
        )
        .fetch_one(&self.pool)
        .await?;
        Ok(row)
    }
}

fn default_artefact_dir() -> std::path::PathBuf {
    std::env::var("T3PT_ARTEFACT_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| std::path::PathBuf::from("./artefacts"))
}

fn connect_options(url: &str, kind: DbBackendKind, pooled: bool) -> anyhow::Result<PgConnectOptions> {
    let mut opts = PgConnectOptions::from_str(url)?;
    if kind == DbBackendKind::Neon {
        opts = opts.ssl_mode(PgSslMode::Require);
    }
    if pooled {
        opts = opts.statement_cache_capacity(0);
    }
    Ok(opts)
}

pub(crate) fn escape_like_pattern(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '%' => out.push_str("\\%"),
            '_' => out.push_str("\\_"),
            _ => out.push(ch),
        }
    }
    out
}
