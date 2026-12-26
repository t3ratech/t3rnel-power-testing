//! Single startup configuration loader reading `~/.t3pt/config.toml`,
//! environment variables, and validated database overrides without mutating `std::env`.

use crate::crypto::{resolve_master_key_strict, CryptoError, VaultMasterKey};
use crate::enums::HostTier;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Keys that operators may safely view/override at runtime via settings endpoints.
/// Commands, filesystem paths, upstream URLs, and secrets are strictly excluded.
pub const SETTINGS_ALLOWLIST: &[&str] = &[
    "T3PT_MODEL_FAST",
    "T3PT_MODEL_REASONING",
    "T3PT_MODEL_VISION",
    "T3PT_BROWSER_DRIVER",
    "T3PT_DEVICE_DRIVER",
    "T3PT_SESSION_PROFILE",
    "T3PT_PROJECT",
    "RUST_LOG",
    // `on` (default) or `off`: the operator's switch for the automatic export to t3c.
    "integrations.auto_export",
];

pub fn is_allowed_setting_key(key: &str) -> bool {
    SETTINGS_ALLOWLIST.contains(&key.trim())
}

pub fn validate_setting_write(key: &str, value: &str) -> Result<(), String> {
    let k = key.trim();
    if !is_allowed_setting_key(k) {
        return Err(format!(
            "setting '{}' is not on the non-secret runtime allowlist",
            k
        ));
    }
    if value.contains('\0') || value.contains('\n') || value.contains('\r') {
        return Err("setting value must not contain control characters".into());
    }
    if k == "T3PT_BROWSER_DRIVER"
        && !matches!(
            value.trim(),
            "t3rnel" | "playwright-mcp" | "cdp" | "flutter-web"
        )
    {
        return Err(format!("invalid browser driver '{}'", value));
    }
    if k == "T3PT_DEVICE_DRIVER" && !matches!(value.trim(), "adb" | "artemis") {
        return Err(format!("invalid device driver '{}'", value));
    }
    if k == "integrations.auto_export" && !matches!(value.trim(), "on" | "off") {
        return Err(format!("integrations.auto_export must be on or off, not '{}'", value));
    }
    Ok(())
}

#[derive(Clone, Serialize, Deserialize)]
pub struct EngineConfig {
    pub home_dir: PathBuf,
    pub bind: String,
    pub local_only: bool,
    pub database_url: Option<String>,
    pub database_unpooled_url: Option<String>,
    pub db_max_conns: u32,
    pub artefact_dir: PathBuf,
    pub console_dir: Option<PathBuf>,
    pub knowledge_pack: PathBuf,
    pub embedded_worker: bool,
    pub api_token: Option<String>,
    pub allowed_origins: Vec<String>,
    pub allowed_hosts: Vec<String>,
    pub host_tier: HostTier,
    pub t3rnel_base_url: Option<String>,
    pub t3rnel_token: Option<String>,
    pub project_tag: String,
    pub llm_base_url: Option<String>,
    pub llm_api_key: Option<String>,
    pub model_fast: String,
    pub model_reasoning: String,
    pub model_vision: String,
    pub browser_driver: String,
    pub device_driver: String,
    pub session_profile: String,
    pub cdp_port: u16,
    pub adb_serial: Option<String>,
    pub witness_db_url: Option<String>,
    pub plugin_socket: PathBuf,
    pub telemetry_enabled: bool,
    /// The T3rnel cloud that keeps encrypted sync.
    pub sync_url: String,
}

pub const DEFAULT_SYNC_URL: &str = "https://power-testing.t3ratech.co.zw";

impl std::fmt::Debug for EngineConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EngineConfig")
            .field("home_dir", &self.home_dir)
            .field("bind", &self.bind)
            .field("local_only", &self.local_only)
            .field("database_url", &self.database_url.as_ref().map(|_| "[REDACTED]"))
            .field("db_max_conns", &self.db_max_conns)
            .field("artefact_dir", &self.artefact_dir)
            .field("console_dir", &self.console_dir)
            .field("embedded_worker", &self.embedded_worker)
            .field("api_token", &self.api_token.as_ref().map(|_| "[REDACTED]"))
            .field("allowed_origins", &self.allowed_origins)
            .field("allowed_hosts", &self.allowed_hosts)
            .field("host_tier", &self.host_tier)
            .field("t3rnel_base_url", &self.t3rnel_base_url)
            .field("t3rnel_token", &self.t3rnel_token.as_ref().map(|_| "[REDACTED]"))
            .field("project_tag", &self.project_tag)
            .field("llm_base_url", &self.llm_base_url)
            .field("llm_api_key", &self.llm_api_key.as_ref().map(|_| "[REDACTED]"))
            .field("model_fast", &self.model_fast)
            .field("model_reasoning", &self.model_reasoning)
            .field("model_vision", &self.model_vision)
            .field("browser_driver", &self.browser_driver)
            .field("device_driver", &self.device_driver)
            .field("sync_url", &self.sync_url)
            .finish()
    }
}

impl Default for EngineConfig {
    fn default() -> Self {
        let home_dir = resolve_home_dir();
        Self {
            home_dir: home_dir.clone(),
            bind: "127.0.0.1:8080".into(),
            local_only: false,
            database_url: None,
            database_unpooled_url: None,
            db_max_conns: 16,
            artefact_dir: PathBuf::from("./artefacts"),
            console_dir: None,
            knowledge_pack: PathBuf::from("./knowledge"),
            embedded_worker: true,
            api_token: None,
            allowed_origins: vec![
                "http://127.0.0.1:3000".into(),
                "http://localhost:3000".into(),
                "http://127.0.0.1:8080".into(),
                "http://localhost:8080".into(),
            ],
            allowed_hosts: vec![],
            host_tier: HostTier::Tier0,
            t3rnel_base_url: None,
            t3rnel_token: None,
            project_tag: "default".into(),
            llm_base_url: None,
            llm_api_key: None,
            model_fast: "gpt-4o-mini".into(),
            model_reasoning: "gpt-4o".into(),
            model_vision: "gpt-4o".into(),
            browser_driver: "t3rnel".into(),
            device_driver: "adb".into(),
            session_profile: "power-testing".into(),
            cdp_port: 9222,
            adb_serial: None,
            witness_db_url: None,
            plugin_socket: home_dir.join("plugin.sock"),
            telemetry_enabled: true,
            sync_url: DEFAULT_SYNC_URL.into(),
        }
    }
}

impl EngineConfig {
    /// Loads configuration once at process startup:
    /// defaults -> `~/.t3pt/config.toml` -> environment variables.
    pub fn load() -> Result<Self> {
        let home_dir = resolve_home_dir();
        let config_path = home_dir.join("config.toml");
        let file_map = if config_path.exists() {
            let content = std::fs::read_to_string(&config_path)
                .with_context(|| format!("read {}", config_path.display()))?;
            parse_simple_toml(&content)?
        } else {
            BTreeMap::new()
        };
        Ok(Self::from_sources(home_dir, &file_map, |k| {
            std::env::var(k).ok()
        }))
    }

    pub fn from_sources<F>(
        home_dir: PathBuf,
        toml_kv: &BTreeMap<String, String>,
        env_get: F,
    ) -> Self
    where
        F: Fn(&str) -> Option<String>,
    {
        let mut cfg = Self {
            home_dir: home_dir.clone(),
            plugin_socket: home_dir.join("plugin.sock"),
            ..Self::default()
        };

        let pick = |env_keys: &[&str], toml_keys: &[&str]| -> Option<String> {
            for ek in env_keys {
                if let Some(v) = env_get(ek) {
                    if !v.trim().is_empty() {
                        return Some(v.trim().to_string());
                    }
                }
            }
            for tk in toml_keys {
                if let Some(v) = toml_kv.get(*tk) {
                    if !v.trim().is_empty() {
                        return Some(v.trim().to_string());
                    }
                }
            }
            None
        };

        if let Some(v) = pick(&["T3PT_BIND"], &["server.bind", "bind"]) {
            cfg.bind = v;
        }
        if let Some(v) = pick(&["T3PT_LOCAL_ONLY"], &["server.local_only", "local_only"]) {
            cfg.local_only = v == "1" || v.eq_ignore_ascii_case("true");
        }
        cfg.database_url = pick(&["DATABASE_URL"], &["database.url", "database_url"]);
        cfg.database_unpooled_url = pick(
            &["DATABASE_URL_UNPOOLED", "T3PT_DATABASE_URL_UNPOOLED"],
            &["database.unpooled_url", "database_unpooled_url"],
        );
        if let Some(v) = pick(&["T3PT_DB_MAX_CONNS"], &["database.max_conns"]) {
            if let Ok(n) = v.parse::<u32>() {
                cfg.db_max_conns = n.clamp(1, 128);
            }
        }
        if let Some(v) = pick(&["T3PT_ARTEFACT_DIR"], &["server.artefact_dir", "artefact_dir"]) {
            cfg.artefact_dir = PathBuf::from(v);
        }
        if let Some(v) = pick(&["T3PT_CONSOLE_DIR"], &["server.console_dir", "console_dir"]) {
            cfg.console_dir = Some(PathBuf::from(v));
        }
        if let Some(v) = pick(&["T3PT_KNOWLEDGE_PACK"], &["knowledge.pack", "knowledge_pack"]) {
            cfg.knowledge_pack = PathBuf::from(v);
        }
        if let Some(v) = pick(&["T3PT_EMBEDDED_WORKER"], &["server.embedded_worker"]) {
            cfg.embedded_worker = !(v == "0" || v.eq_ignore_ascii_case("false"));
        }
        cfg.api_token = pick(&["T3PT_API_TOKEN"], &["auth.api_token", "api_token"]);
        if let Some(v) = pick(&["T3PT_ALLOWED_ORIGINS"], &["auth.allowed_origins"]) {
            cfg.allowed_origins = split_csv(&v);
        }
        if let Some(v) = pick(&["T3PT_ALLOWED_HOSTS"], &["auth.allowed_hosts"]) {
            cfg.allowed_hosts = split_csv(&v);
        }
        if let Some(v) = pick(&["T3PT_TIER"], &["host.tier"]) {
            cfg.host_tier = match v.as_str() {
                "1" | "tier1" => HostTier::Tier1,
                "2" | "tier2" => HostTier::Tier2,
                _ => HostTier::Tier0,
            };
        }
        cfg.t3rnel_base_url = pick(&["T3RNEL_BASE_URL"], &["host.t3rnel_base_url"]);
        cfg.t3rnel_token = pick(
            &["T3RNEL_TOKEN", "T3RNEL_LLM_TOKEN"],
            &["host.t3rnel_token"],
        );
        if let Some(v) = pick(&["T3PT_PROJECT"], &["host.project"]) {
            cfg.project_tag = v;
        }
        cfg.llm_base_url = pick(
            &["T3PT_LLM_BASE_URL", "OPENAI_BASE_URL"],
            &["llm.base_url"],
        );
        cfg.llm_api_key = pick(
            &["T3PT_LLM_API_KEY", "OPENAI_API_KEY", "OPENROUTER_API_KEY"],
            &["llm.api_key"],
        );
        if let Some(v) = pick(&["T3PT_MODEL_FAST"], &["llm.model_fast"]) {
            cfg.model_fast = v;
        }
        if let Some(v) = pick(&["T3PT_MODEL_REASONING"], &["llm.model_reasoning"]) {
            cfg.model_reasoning = v;
        }
        if let Some(v) = pick(&["T3PT_MODEL_VISION"], &["llm.model_vision"]) {
            cfg.model_vision = v;
        }
        if let Some(v) = pick(&["T3PT_BROWSER_DRIVER"], &["drivers.browser"]) {
            cfg.browser_driver = v;
        }
        if let Some(v) = pick(&["T3PT_DEVICE_DRIVER"], &["drivers.device"]) {
            cfg.device_driver = v;
        }
        if let Some(v) = pick(&["T3PT_SESSION_PROFILE"], &["drivers.session_profile"]) {
            cfg.session_profile = v;
        }
        if let Some(v) = pick(&["T3PT_CDP_PORT"], &["drivers.cdp_port"]) {
            if let Ok(p) = v.parse::<u16>() {
                cfg.cdp_port = p;
            }
        }
        cfg.adb_serial = pick(&["T3PT_ADB_SERIAL", "ANDROID_SERIAL"], &["drivers.adb_serial"]);
        cfg.witness_db_url = pick(&["T3PT_WITNESS_DB_URL"], &["witness.db_url"]);
        if let Some(v) = pick(&["T3PT_PLUGIN_SOCKET"], &["plugin.socket"]) {
            cfg.plugin_socket = PathBuf::from(v);
        }
        if let Some(v) = pick(&["T3PT_TELEMETRY"], &["telemetry.enabled"]) {
            cfg.telemetry_enabled = !(v == "0" || v.eq_ignore_ascii_case("false"));
        }
        if let Some(v) = pick(&["T3PT_SYNC_URL"], &["sync.url", "sync_url"]) {
            cfg.sync_url = v;
        }

        cfg
    }

    pub fn resolve_vault_master_key(&self) -> Result<VaultMasterKey, CryptoError> {
        resolve_master_key_strict(Some(&self.home_dir))
    }

    /// Merges allowlisted database setting overrides in memory without mutating process env.
    pub fn apply_allowlisted_setting(&mut self, key: &str, value: &str) {
        if validate_setting_write(key, value).is_err() {
            return;
        }
        match key {
            "T3PT_MODEL_FAST" => self.model_fast = value.to_string(),
            "T3PT_MODEL_REASONING" => self.model_reasoning = value.to_string(),
            "T3PT_MODEL_VISION" => self.model_vision = value.to_string(),
            "T3PT_BROWSER_DRIVER" => self.browser_driver = value.to_string(),
            "T3PT_DEVICE_DRIVER" => self.device_driver = value.to_string(),
            "T3PT_SESSION_PROFILE" => self.session_profile = value.to_string(),
            "T3PT_PROJECT" => self.project_tag = value.to_string(),
            _ => {}
        }
    }

    pub fn allowlisted_snapshot(&self) -> BTreeMap<String, String> {
        BTreeMap::from([
            ("T3PT_MODEL_FAST".into(), self.model_fast.clone()),
            ("T3PT_MODEL_REASONING".into(), self.model_reasoning.clone()),
            ("T3PT_MODEL_VISION".into(), self.model_vision.clone()),
            ("T3PT_BROWSER_DRIVER".into(), self.browser_driver.clone()),
            ("T3PT_DEVICE_DRIVER".into(), self.device_driver.clone()),
            ("T3PT_SESSION_PROFILE".into(), self.session_profile.clone()),
            ("T3PT_PROJECT".into(), self.project_tag.clone()),
        ])
    }
}

pub fn resolve_home_dir() -> PathBuf {
    if let Ok(h) = std::env::var("T3PT_HOME") {
        let t = h.trim();
        if !t.is_empty() {
            return expand_tilde(t);
        }
    }
    if let Ok(h) = std::env::var("HOME") {
        if !h.trim().is_empty() {
            return PathBuf::from(h).join(".t3pt");
        }
    }
    PathBuf::from(".t3pt")
}

fn expand_tilde(p: &str) -> PathBuf {
    if let Some(rest) = p.strip_prefix("~/") {
        if let Ok(h) = std::env::var("HOME") {
            return PathBuf::from(h).join(rest);
        }
    }
    PathBuf::from(p)
}

fn split_csv(s: &str) -> Vec<String> {
    s.split(',')
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(String::from)
        .collect()
}

/// Minimal strict TOML subset parser for `[section]` and `key = value` configuration files.
pub fn parse_simple_toml(input: &str) -> Result<BTreeMap<String, String>> {
    let mut out = BTreeMap::new();
    let mut section = String::new();
    for (idx, raw_line) in input.lines().enumerate() {
        let stripped = strip_toml_comment(raw_line).trim();
        if stripped.is_empty() {
            continue;
        }
        if stripped.starts_with('[') && stripped.ends_with(']') {
            let name = stripped[1..stripped.len() - 1].trim();
            if name.is_empty() || name.contains(char::is_whitespace) {
                bail!("invalid config.toml section header at line {}", idx + 1);
            }
            section = name.to_string();
            continue;
        }
        let Some((k_raw, v_raw)) = stripped.split_once('=') else {
            bail!("invalid config.toml assignment at line {}", idx + 1);
        };
        let key = k_raw.trim();
        let val = unquote_toml_value(v_raw.trim());
        let full_key = if section.is_empty() {
            key.to_string()
        } else {
            format!("{section}.{key}")
        };
        out.insert(full_key, val);
    }
    Ok(out)
}

fn strip_toml_comment(line: &str) -> &str {
    let mut in_single = false;
    let mut in_double = false;
    let mut prev_escape = false;
    for (idx, ch) in line.char_indices() {
        if prev_escape {
            prev_escape = false;
            continue;
        }
        match ch {
            '\\' if in_double => prev_escape = true,
            '"' if !in_single => in_double = !in_double,
            '\'' if !in_double => in_single = !in_single,
            '#' if !in_single && !in_double => return &line[..idx],
            _ => {}
        }
    }
    line
}

fn unquote_toml_value(v: &str) -> String {
    if v.len() >= 2 && ((v.starts_with('"') && v.ends_with('"')) || (v.starts_with('\'') && v.ends_with('\''))) {
        return v[1..v.len() - 1].to_string();
    }
    if v.starts_with('[') && v.ends_with(']') {
        let inner = &v[1..v.len() - 1];
        return inner
            .split(',')
            .map(|p| unquote_toml_value(p.trim()))
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(",");
    }
    v.to_string()
}

/// Checks whether a bind address is strictly loopback (`127.0.0.1` or `::1` or `localhost`).
pub fn is_loopback_bind(bind: &str) -> bool {
    let host_part = if let Some(rest) = bind.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        bind.rsplit_once(':').map(|(h, _)| h).unwrap_or(bind)
    };
    matches!(host_part, "127.0.0.1" | "::1" | "localhost")
}

/// Helper to read `Path` existence safely.
pub fn config_file_path(home_dir: &Path) -> PathBuf {
    home_dir.join("config.toml")
}

#[cfg(test)]
mod setting_tests {
    use super::*;

    #[test]
    fn auto_export_switch_is_an_allowlisted_on_off_setting() {
        assert!(is_allowed_setting_key("integrations.auto_export"));
        assert!(validate_setting_write("integrations.auto_export", "off").is_ok());
        assert!(validate_setting_write("integrations.auto_export", "on").is_ok());
        assert!(validate_setting_write("integrations.auto_export", "maybe").is_err());
    }

    #[test]
    fn engine_state_keys_are_not_operator_settings() {
        for k in ["integrations.list", "integrations.exported.zoho-projects.abc"] {
            assert!(!is_allowed_setting_key(k), "{k} must stay out of the settings API");
        }
    }
}
