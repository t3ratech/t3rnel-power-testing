//! Concrete journey runners: WitnessRunner, CheckRunner, Driver ActorRunner, JourneyLookup.

use crate::executor::{ActorRunner, CheckOutcome, CheckRunner, JourneyLookup, WitnessRunner};
use async_trait::async_trait;
use regex::Regex;
use serde_json::Value;
use sqlx::{postgres::PgPoolOptions, PgPool, Row};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use t3rnel_power_testing_checks::{run_for_observation, ArtefactFetcher, Registry};
use t3rnel_power_testing_core::*;
use t3rnel_power_testing_gateway::{
    validate_resolved_target, DriverAction, GatewayDriverHandle,
};
use t3rnel_power_testing_store::{self as store, Store};

const MAX_WITNESS_BODY_BYTES: usize = 2 * 1024 * 1024;

pub struct StoreWitnessRunner {
    pub store: Store,
    pub client: reqwest::Client,
    pub sut_db_url: Option<String>,
    pub witness_pool: Option<PgPool>,
    pub sut_log_path: Option<String>,
    pub mail_sink_url: Option<String>,
    pub target_env: EnvironmentTag,
}

impl StoreWitnessRunner {
    pub fn from_config(cfg: &EngineConfig, store: Store) -> Self {
        let sut_db_url = cfg
            .witness_db_url
            .clone()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                std::env::var("T3PT_SUT_DATABASE_URL")
                    .ok()
                    .filter(|s| !s.trim().is_empty())
            });
        let witness_pool = sut_db_url.as_deref().and_then(|url| {
            PgPoolOptions::new()
                .max_connections(2)
                .acquire_timeout(Duration::from_secs(5))
                .connect_lazy(url)
                .ok()
        });
        let target_env = if cfg.local_only {
            EnvironmentTag::Local
        } else {
            EnvironmentTag::Staging
        };
        Self {
            store,
            client: reqwest::Client::builder()
                .timeout(Duration::from_secs(10))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
            sut_db_url,
            witness_pool,
            sut_log_path: std::env::var("T3PT_SUT_LOG_PATH")
                .ok()
                .filter(|s| !s.trim().is_empty()),
            mail_sink_url: std::env::var("T3PT_MAIL_SINK_URL")
                .ok()
                .filter(|s| !s.trim().is_empty()),
            target_env,
        }
    }

    pub fn from_env(store: Store) -> Self {
        let cfg = EngineConfig::load().unwrap_or_default();
        Self::from_config(&cfg, store)
    }
}

/// Validates that `sql` is strictly a single read-only `SELECT` without comments,
/// dollar-quoting, writable CTEs, locks, or dangerous Postgres functions.
pub fn validate_readonly_sql(sql: &str) -> Result<(), String> {
    let trimmed = sql.trim();
    if trimmed.is_empty() {
        return Err("db_assert SQL must not be empty".into());
    }
    if trimmed.contains('\0')
        || trimmed.contains(';')
        || trimmed.contains("--")
        || trimmed.contains("/*")
        || trimmed.contains("*/")
        || trimmed.contains('$')
    {
        return Err("db_assert SQL contains forbidden delimiter, comment, or dollar-quote".into());
    }

    let stripped = strip_single_quoted_literals(trimmed)?;
    let tokens = tokenize_sql_identifiers(&stripped);
    let Some(first) = tokens.first() else {
        return Err("db_assert SQL contains no tokens".into());
    };
    if first != "SELECT" {
        return Err("db_assert only allows read-only SELECT statements".into());
    }

    const FORBIDDEN_KEYWORDS: &[&str] = &[
        "INSERT",
        "UPDATE",
        "DELETE",
        "DROP",
        "ALTER",
        "TRUNCATE",
        "GRANT",
        "REVOKE",
        "CREATE",
        "REPLACE",
        "MERGE",
        "CALL",
        "DO",
        "COPY",
        "EXECUTE",
        "PREPARE",
        "DEALLOCATE",
        "SET",
        "RESET",
        "LOCK",
        "VACUUM",
        "ANALYZE",
        "CLUSTER",
        "REINDEX",
        "COMMENT",
        "WITH",
        "INTO",
        "FOR",
        "PG_SLEEP",
        "PG_READ_FILE",
        "PG_READ_BINARY_FILE",
        "PG_LS_DIR",
        "PG_STAT_FILE",
        "PG_TERMINATE_BACKEND",
        "PG_CANCEL_BACKEND",
        "DBLINK",
        "DBLINK_EXEC",
        "LO_IMPORT",
        "LO_EXPORT",
        "LO_GET",
        "LO_PUT",
        "QUERY_TO_XML",
    ];
    for tok in &tokens {
        if FORBIDDEN_KEYWORDS.contains(&tok.as_str()) {
            return Err(format!("db_assert rejected forbidden SQL token '{}'", tok));
        }
    }
    Ok(())
}

fn strip_single_quoted_literals(sql: &str) -> Result<String, String> {
    let mut out = String::with_capacity(sql.len());
    let mut chars = sql.chars().peekable();
    let mut in_quote = false;
    while let Some(c) = chars.next() {
        if in_quote {
            if c == '\'' {
                if chars.peek() == Some(&'\'') {
                    chars.next();
                } else {
                    in_quote = false;
                }
            }
        } else if c == '\'' {
            in_quote = true;
            out.push(' ');
        } else {
            out.push(c);
        }
    }
    if in_quote {
        return Err("db_assert SQL has an unterminated string literal".into());
    }
    Ok(out)
}

fn tokenize_sql_identifiers(sql: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    for ch in sql.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            cur.push(ch.to_ascii_uppercase());
        } else if !cur.is_empty() {
            tokens.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    tokens
}

async fn run_readonly_count_query(pool: &PgPool, sql: &str) -> Result<i64, String> {
    let fut = async {
        let mut tx = pool.begin().await.map_err(|e| format!("db_assert tx begin: {e}"))?;
        sqlx::query("SET TRANSACTION READ ONLY")
            .execute(&mut *tx)
            .await
            .map_err(|e| format!("db_assert read-only guard: {e}"))?;
        sqlx::query("SET LOCAL statement_timeout = '3000ms'")
            .execute(&mut *tx)
            .await
            .map_err(|e| format!("db_assert timeout guard: {e}"))?;
        let row = sqlx::query(sql)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| format!("db_assert query: {e}"))?;
        let _ = tx.rollback().await;
        Ok::<i64, String>(row.and_then(|r| r.try_get::<i64, _>(0).ok()).unwrap_or(0))
    };

    tokio::time::timeout(Duration::from_secs(5), fut)
        .await
        .map_err(|_| "db_assert timed out after 5s".to_string())?
}

#[async_trait]
impl WitnessRunner for StoreWitnessRunner {
    async fn db_assert(&self, probe: &str, assertion: &Value) -> Result<bool, String> {
        if assertion.get("database_url").is_some() {
            return Err(
                "db_assert forbids per-step database_url; configure T3PT_WITNESS_DB_URL at startup"
                    .into(),
            );
        }

        let sql = assertion
            .get("sql")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .ok_or_else(|| format!("db_assert probe '{probe}' requires `sql` string in assertion"))?;
        validate_readonly_sql(sql)?;

        let pool = self
            .witness_pool
            .as_ref()
            .or_else(|| self.store.pg())
            .ok_or_else(|| "db_assert requires a configured PostgreSQL witness pool".to_string())?;

        let count = run_readonly_count_query(pool, sql).await?;
        if let Some(exact) = assertion.get("equals").and_then(|v| v.as_i64()) {
            return Ok(count == exact);
        }
        let min = assertion.get("min").and_then(|v| v.as_i64()).unwrap_or(1);
        Ok(count >= min)
    }

    async fn log_assert(
        &self,
        probe: &str,
        pattern: &str,
        expect_count: Option<u32>,
    ) -> Result<bool, String> {
        let text = if probe.starts_with("http://") || probe.starts_with("https://") {
            validate_resolved_target(probe, self.target_env, true)
                .await
                .map_err(|e| format!("log probe URL blocked: {e}"))?;
            let resp = self
                .client
                .get(probe)
                .send()
                .await
                .map_err(|e| format!("log probe fetch: {e}"))?;
            let bytes = resp.bytes().await.map_err(|e| format!("log probe bytes: {e}"))?;
            if bytes.len() > MAX_WITNESS_BODY_BYTES {
                return Err(format!("log probe exceeded {} byte limit", MAX_WITNESS_BODY_BYTES));
            }
            String::from_utf8_lossy(&bytes).to_string()
        } else {
            let configured = self
                .sut_log_path
                .as_ref()
                .ok_or_else(|| format!("log probe '{probe}' denied without configured T3PT_SUT_LOG_PATH"))?;
            let target = std::path::Path::new(configured);
            let meta = std::fs::metadata(target)
                .map_err(|e| format!("log stat {}: {e}", target.display()))?;
            if meta.len() > MAX_WITNESS_BODY_BYTES as u64 {
                return Err(format!("log file exceeded {} byte limit", MAX_WITNESS_BODY_BYTES));
            }
            std::fs::read_to_string(target)
                .map_err(|e| format!("log read {}: {e}", target.display()))?
        };

        let re = Regex::new(pattern).map_err(|e| format!("invalid log regex: {e}"))?;
        let matches = re.find_iter(&text).count() as u32;
        Ok(match expect_count {
            Some(expected) => matches >= expected,
            None => matches >= 1,
        })
    }

    async fn event_assert(
        &self,
        run_id: RunId,
        kind: &str,
        min_count: Option<u32>,
    ) -> Result<bool, String> {
        let ek: EventKind = serde_json::from_value(Value::String(kind.to_string()))
            .unwrap_or_else(|_| EventKind::Other(kind.to_string()));
        let count = store::events::count_kind(&self.store, run_id, &ek, 0)
            .await
            .map_err(|e| e.to_string())?;
        Ok(count >= min_count.unwrap_or(1) as u64)
    }

    async fn mail_assert(
        &self,
        persona: &str,
        subject: Option<&str>,
        link: Option<&str>,
    ) -> Result<bool, String> {
        let sink = self
            .mail_sink_url
            .clone()
            .ok_or("T3PT_MAIL_SINK_URL not configured")?;
        let endpoint = if sink.ends_with("/messages") || sink.ends_with("/mail") {
            sink
        } else {
            format!("{}/api/v1/messages", sink.trim_end_matches('/'))
        };
        validate_resolved_target(&endpoint, self.target_env, true)
            .await
            .map_err(|e| format!("mail sink URL blocked: {e}"))?;
        let resp = self
            .client
            .get(&endpoint)
            .send()
            .await
            .map_err(|e| format!("mail sink request: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("mail sink HTTP {}", resp.status()));
        }
        let body: Value = resp.json().await.map_err(|e| format!("mail json: {e}"))?;
        let messages = body
            .get("messages")
            .and_then(|v| v.as_array())
            .or_else(|| body.as_array())
            .cloned()
            .unwrap_or_default();

        let p_low = persona.to_ascii_lowercase();
        let found = messages.iter().any(|m| {
            let text = m.to_string().to_ascii_lowercase();
            let has_persona = text.contains(&p_low);
            let has_subject = subject
                .map(|s| text.contains(&s.to_ascii_lowercase()))
                .unwrap_or(true);
            let has_link = link
                .map(|l| text.contains(&l.to_ascii_lowercase()))
                .unwrap_or(true);
            has_persona && has_subject && has_link
        });
        Ok(found)
    }

    async fn witness_assert(
        &self,
        probe: &str,
        assertion: &Value,
        timeout_ms: u64,
    ) -> Result<bool, String> {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms.max(200));
        loop {
            match self.db_assert(probe, assertion).await {
                Ok(true) => return Ok(true),
                Err(e) if e.contains("rejected") || e.contains("forbids") => return Err(e),
                _ => {}
            }
            if Instant::now() >= deadline {
                return Ok(false);
            }
            tokio::time::sleep(Duration::from_millis(350)).await;
        }
    }
}

pub struct StoreJourneyLookup {
    pub store: Store,
    pub project_id: ProjectId,
}

#[async_trait]
impl JourneyLookup for StoreJourneyLookup {
    async fn get(&self, name: &str) -> Result<Journey, String> {
        if let Ok(id) = JourneyId::parse(name) {
            if let Some(j) = store::misc::get_journey(&self.store, id)
                .await
                .map_err(|e| e.to_string())?
            {
                return Ok(j);
            }
        }
        let list = store::misc::journeys_for_project(&self.store, self.project_id)
            .await
            .map_err(|e| e.to_string())?;
        list.into_iter()
            .find(|j| j.name.eq_ignore_ascii_case(name))
            .ok_or_else(|| format!("journey '{}' not found", name))
    }
}

pub struct StoreArtefactFetcher {
    pub store: Store,
}

#[async_trait]
impl ArtefactFetcher for StoreArtefactFetcher {
    async fn fetch(&self, observation: &Observation, role: &str) -> Option<String> {
        let sha = observation
            .artefacts
            .iter()
            .find(|a| a.role == role)
            .map(|a| a.sha512.clone())?;
        let bytes = self.store.artefacts().get(&sha).ok()?;
        Some(String::from_utf8_lossy(&bytes).to_string())
    }
}

pub struct StoreCheckRunner {
    pub store: Store,
    pub run_id: RunId,
}

#[async_trait]
impl CheckRunner for StoreCheckRunner {
    async fn run_checks(
        &self,
        ids: &[CheckId],
        observation: Option<&ObservationId>,
    ) -> Result<Vec<CheckOutcome>, String> {
        let obs = match observation {
            Some(oid) => store::observations::get(&self.store, *oid)
                .await
                .map_err(|e| e.to_string())?,
            None => store::observations::for_run(&self.store, self.run_id, 1)
                .await
                .map_err(|e| e.to_string())?
                .into_iter()
                .next(),
        };
        let Some(obs) = obs else {
            return Ok(ids
                .iter()
                .map(|id| CheckOutcome {
                    check_id: id.clone(),
                    passed: false,
                    detail: "no observation captured".into(),
                    severity_if_fail: Some(Severity::Low),
                })
                .collect());
        };
        let reg = Registry::new();
        let fetcher = StoreArtefactFetcher {
            store: self.store.clone(),
        };
        let res = run_for_observation(&self.store, &reg, &fetcher, &obs, ids)
            .await
            .map_err(|e| e.to_string())?;
        Ok(res
            .into_iter()
            .map(|r| CheckOutcome {
                check_id: r.check_id,
                passed: matches!(r.verdict, ClaimVerdict::Verified | ClaimVerdict::Untestable),
                detail: r.detail,
                severity_if_fail: if r.verdict == ClaimVerdict::Violated {
                    Some(r.severity)
                } else {
                    None
                },
            })
            .collect())
    }
}

/// Goals the driver can carry out by itself: `navigate:<url>` and `click:<text>`.
/// Anything else is a goal in words, which needs an agent to pursue it.
pub fn is_scripted_goal(goal: &str) -> bool {
    let g = goal.trim_start();
    g.starts_with("navigate:") || g.starts_with("click:")
}

/// Runs scripted goals only. A goal in words is recorded with a snapshot and reported
/// as not achieved: this runner used to snapshot and pass any goal whose page had no
/// errors, so journeys were "verified" without a single action.
pub struct DriverActorRunner {
    pub drivers: Arc<tokio::sync::RwLock<HashMap<SurfaceId, Arc<GatewayDriverHandle>>>>,
    pub store: Store,
    pub run_id: RunId,
}

#[async_trait]
impl ActorRunner for DriverActorRunner {
    async fn drive_ui(
        &self,
        surface: SurfaceId,
        persona: Option<&str>,
        goal: &str,
        _max_steps: Option<u32>,
        _context_id: ContextId,
    ) -> Result<DriveResult, String> {
        let drv = {
            let guard = self.drivers.read().await;
            guard
                .get(&surface)
                .cloned()
                .ok_or_else(|| format!("no open driver for surface {}", surface))?
        };
        if let Some(rest) = goal.strip_prefix("navigate:") {
            drv.act(
                AgentRole::Actor,
                DriverAction::Navigate {
                    url: rest.trim().to_string(),
                },
            )
            .await
            .map_err(|e| e.to_string())?;
        } else if let Some(rest) = goal.strip_prefix("click:") {
            drv.act(
                AgentRole::Actor,
                DriverAction::ClickText {
                    text: rest.trim().to_string(),
                },
            )
            .await
            .map_err(|e| e.to_string())?;
        }
        let snap = drv
            .snapshot(AgentRole::Actor)
            .await
            .map_err(|e| e.to_string())?;
        let fp = Observation::compute_fingerprint(&snap.url, &snap.title, &[], &[]);
        let obs = Observation {
            id: ObservationId::new(),
            run_id: self.run_id,
            surface_id: surface,
            url: snap.url.clone(),
            state_fingerprint: fp,
            persona: persona.map(String::from),
            theme: None,
            locale: None,
            viewport: None,
            build: BuildIdentity::default(),
            artefacts: vec![],
            summary: ObservationSummary {
                title: if snap.title.is_empty() { None } else { Some(snap.title.clone()) },
                headings: vec![],
                landmark_roles: vec![],
                interactive_count: snap.elements.len(),
                console_errors: snap.console_errors.len(),
                failed_requests: snap.failed_requests.len(),
                notes: vec![format!("goal: {}", goal)],
            },
            captured_at: chrono::Utc::now(),
        };
        let obs_id = store::observations::insert(&self.store, &obs)
            .await
            .map_err(|e| e.to_string())?;
        let scripted = is_scripted_goal(goal);
        let ok = scripted && snap.failed_requests.is_empty() && snap.console_errors.is_empty();
        let mut notes = vec![format!("captured {} interactive elements", snap.elements.len())];
        if !scripted {
            notes.push(
                "goal is in words; the deterministic runner only executes navigate:/click: goals"
                    .into(),
            );
        }
        Ok(DriveResult {
            goal_achieved: ok,
            steps: vec![DriveStepRecord {
                step: 1,
                action: goal.to_string(),
                ok,
                observation_id: Some(obs_id),
                detail: Some(format!("url={}", snap.url)),
            }],
            final_observation: Some(obs_id),
            stuck_events: vec![],
            notes,
        })
    }
}

#[cfg(test)]
mod scripted_goal_tests {
    use super::*;

    #[test]
    fn only_navigate_and_click_goals_are_scripted() {
        assert!(is_scripted_goal("navigate: https://x/"));
        assert!(is_scripted_goal("  click: Agree & Continue"));
        assert!(!is_scripted_goal("Reach checkout page showing payment options"));
        assert!(!is_scripted_goal("complete payment, then navigate: /orders"));
    }
}
