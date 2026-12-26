//! Runtime settings: operator-managed allowlisted overrides merged into EngineConfig in memory.

use crate::Store;
use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use t3rnel_power_testing_core::{is_allowed_setting_key, validate_setting_write, EngineConfig};

#[derive(Debug, Clone, sqlx::FromRow, Serialize, Deserialize)]
pub struct SettingRow {
    pub key: String,
    pub value: String,
    pub updated_at: DateTime<Utc>,
}

pub async fn get(store: &Store, key: &str) -> Result<Option<String>> {
    if !is_allowed_setting_key(key) {
        return Ok(None);
    }
    let v: Option<String> = sqlx::query_scalar("SELECT value FROM settings WHERE key=$1")
        .bind(key.trim())
        .fetch_optional(store.pool())
        .await?;
    Ok(v)
}

pub async fn set(store: &Store, key: &str, value: &str) -> Result<()> {
    validate_setting_write(key, value).map_err(|e| anyhow::anyhow!(e))?;
    sqlx::query(
        "INSERT INTO settings (key, value, updated_at) VALUES ($1,$2,now())
         ON CONFLICT (key) DO UPDATE SET value=$2, updated_at=now()",
    )
    .bind(key.trim())
    .bind(value)
    .execute(store.pool())
    .await?;
    Ok(())
}

/// Engine-managed state (the integration list, per-finding export markers) shares the `settings`
/// table but is not an operator setting: it is never listed, never merged into `EngineConfig`, and
/// cannot be written through the settings API. Only keys under this prefix are accepted.
pub const STATE_PREFIX: &str = "integrations.";

fn state_key(key: &str) -> Result<&str> {
    let k = key.trim();
    if k.starts_with(STATE_PREFIX) && k.len() > STATE_PREFIX.len() {
        Ok(k)
    } else {
        anyhow::bail!("'{k}' is not an engine state key (must start with '{STATE_PREFIX}')")
    }
}

pub async fn get_state(store: &Store, key: &str) -> Result<Option<String>> {
    let k = state_key(key)?;
    Ok(sqlx::query_scalar("SELECT value FROM settings WHERE key=$1")
        .bind(k)
        .fetch_optional(store.pool())
        .await?)
}

pub async fn set_state(store: &Store, key: &str, value: &str) -> Result<()> {
    let k = state_key(key)?;
    sqlx::query(
        "INSERT INTO settings (key, value, updated_at) VALUES ($1,$2,now())
         ON CONFLICT (key) DO UPDATE SET value=$2, updated_at=now()",
    )
    .bind(k)
    .bind(value)
    .execute(store.pool())
    .await?;
    Ok(())
}

pub async fn delete(store: &Store, key: &str) -> Result<bool> {
    if !is_allowed_setting_key(key) {
        return Ok(false);
    }
    let res = sqlx::query("DELETE FROM settings WHERE key=$1")
        .bind(key.trim())
        .execute(store.pool())
        .await?;
    Ok(res.rows_affected() > 0)
}

pub async fn list(store: &Store) -> Result<Vec<SettingRow>> {
    let rows = sqlx::query_as::<_, SettingRow>("SELECT * FROM settings ORDER BY key")
        .fetch_all(store.pool())
        .await?;
    Ok(rows
        .into_iter()
        .filter(|r| is_allowed_setting_key(&r.key))
        .collect())
}

/// Applies persisted allowlisted settings onto `cfg` without mutating process environment variables.
pub async fn load_allowlisted_into(store: &Store, cfg: &mut EngineConfig) -> Result<usize> {
    let rows = list(store).await?;
    let mut applied = 0usize;
    for r in rows {
        if validate_setting_write(&r.key, &r.value).is_ok() {
            cfg.apply_allowlisted_setting(&r.key, &r.value);
            applied += 1;
        }
    }
    Ok(applied)
}
