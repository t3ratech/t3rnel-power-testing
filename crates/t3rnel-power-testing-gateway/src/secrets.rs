//! Secret brokering over encrypted store vault, optional env vars, and external vault HTTP endpoints.

use crate::policy::normalize_target_host;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use t3rnel_power_testing_core::VaultMasterKey;
use t3rnel_power_testing_store::Store;
use zeroize::Zeroizing;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SecretHandle {
    pub name: String,
    #[serde(default = "default_backend")]
    pub backend: String,
}

fn default_backend() -> String {
    "store".into()
}

impl SecretHandle {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            backend: "store".into(),
        }
    }
    pub fn in_backend(name: impl Into<String>, backend: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            backend: backend.into(),
        }
    }
}

#[async_trait]
pub trait SecretBroker: Send + Sync {
    async fn resolve(&self, handle: &SecretHandle) -> Result<Zeroizing<String>, BrokerError>;
    async fn list_names(&self) -> Result<Vec<String>, BrokerError>;
    async fn health(&self) -> Result<(), BrokerError>;

    /// Resolves a credential and enforces any optional `allowed_hosts` / `host` metadata binding
    /// before returning plaintext so credentials cannot be sent to out-of-scope targets.
    async fn resolve_for_host(
        &self,
        handle: &SecretHandle,
        target_host: Option<&str>,
    ) -> Result<Zeroizing<String>, BrokerError> {
        let raw = self.resolve(handle).await?;
        if let Ok(json) = serde_json::from_str::<serde_json::Value>(raw.as_str()) {
            let mut bound_hosts: Vec<String> = Vec::new();
            if let Some(h) = json.get("host").and_then(|v| v.as_str()) {
                bound_hosts.push(h.to_string());
            }
            if let Some(arr) = json.get("allowed_hosts").and_then(|v| v.as_array()) {
                for item in arr {
                    if let Some(s) = item.as_str() {
                        bound_hosts.push(s.to_string());
                    }
                }
            }
            if !bound_hosts.is_empty() {
                let target = target_host
                    .and_then(normalize_target_host)
                    .ok_or_else(|| {
                        BrokerError::Denied(format!(
                            "host-bound secret '{}' requires a valid target host",
                            handle.name
                        ))
                    })?;
                let matched = bound_hosts
                    .iter()
                    .filter_map(|h| normalize_target_host(h))
                    .any(|allowed| allowed == target);
                if !matched {
                    return Err(BrokerError::Denied(format!(
                        "secret '{}' is not permitted for host '{}'",
                        handle.name, target
                    )));
                }
            }
        }
        Ok(raw)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum BrokerError {
    #[error("secret not found: {0}")]
    NotFound(String),
    #[error("backend error: {0}")]
    Backend(String),
    #[error("denied: {0}")]
    Denied(String),
}

/// Resolves secrets strictly from `T3PT_SECRET_<NAME>` environment variables (no plaintext JSON file cache).
pub struct EnvBroker;

impl EnvBroker {
    pub fn new() -> Self {
        Self
    }

    fn env_key(name: &str) -> String {
        format!(
            "T3PT_SECRET_{}",
            name.to_uppercase().replace(['-', '.'], "_")
        )
    }
}

impl Default for EnvBroker {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl SecretBroker for EnvBroker {
    async fn resolve(&self, handle: &SecretHandle) -> Result<Zeroizing<String>, BrokerError> {
        let key = Self::env_key(&handle.name);
        if let Ok(v) = std::env::var(&key) {
            return Ok(Zeroizing::new(v));
        }
        Err(BrokerError::NotFound(handle.name.clone()))
    }

    async fn list_names(&self) -> Result<Vec<String>, BrokerError> {
        let mut names: Vec<String> = std::env::vars()
            .filter_map(|(k, _)| {
                k.strip_prefix("T3PT_SECRET_")
                    .map(|s| s.to_lowercase().replace('_', "."))
            })
            .collect();
        names.sort();
        names.dedup();
        Ok(names)
    }

    async fn health(&self) -> Result<(), BrokerError> {
        Ok(())
    }
}

/// Encrypted store vault broker (HKDF-SHA512 / Argon2id + XChaCha20-Poly1305).
pub struct StoreVaultBroker {
    store: Store,
    master_key: VaultMasterKey,
}

impl StoreVaultBroker {
    pub fn new(store: Store, master_key: VaultMasterKey) -> Self {
        Self { store, master_key }
    }
}

#[async_trait]
impl SecretBroker for StoreVaultBroker {
    async fn resolve(&self, handle: &SecretHandle) -> Result<Zeroizing<String>, BrokerError> {
        t3rnel_power_testing_store::vault::resolve_secret_with_key(
            &self.store,
            &handle.name,
            &self.master_key,
        )
        .await
        .map_err(|e| BrokerError::Backend(e.to_string()))?
        .ok_or_else(|| BrokerError::NotFound(handle.name.clone()))
    }

    async fn list_names(&self) -> Result<Vec<String>, BrokerError> {
        let metas = t3rnel_power_testing_store::vault::list_meta(&self.store)
            .await
            .map_err(|e| BrokerError::Backend(e.to_string()))?;
        Ok(metas.into_iter().map(|m| m.name).collect())
    }

    async fn health(&self) -> Result<(), BrokerError> {
        self.store
            .health()
            .await
            .map_err(|e| BrokerError::Backend(e.to_string()))
    }
}

/// Fail-closed secret broker used when no `VaultMasterKey` is available.
pub struct LockedSecretBroker;

#[async_trait]
impl SecretBroker for LockedSecretBroker {
    async fn resolve(&self, handle: &SecretHandle) -> Result<Zeroizing<String>, BrokerError> {
        Err(BrokerError::Denied(format!(
            "cannot resolve secret '{}': vault master key unavailable",
            handle.name
        )))
    }

    async fn list_names(&self) -> Result<Vec<String>, BrokerError> {
        Ok(vec![])
    }

    async fn health(&self) -> Result<(), BrokerError> {
        Ok(())
    }
}

/// External vault HTTP broker.
pub struct T3rnelVaultBroker {
    client: reqwest::Client,
    base_url: String,
    token: Zeroizing<String>,
}

impl T3rnelVaultBroker {
    pub fn new(base_url: impl Into<String>, token: impl Into<String>) -> Self {
        Self {
            client: reqwest::Client::new(),
            base_url: base_url.into().trim_end_matches('/').to_string(),
            token: Zeroizing::new(token.into()),
        }
    }
}

#[async_trait]
impl SecretBroker for T3rnelVaultBroker {
    async fn resolve(&self, handle: &SecretHandle) -> Result<Zeroizing<String>, BrokerError> {
        let resp = self
            .client
            .post(format!("{}/api/vault/resolve", self.base_url))
            .bearer_auth(self.token.as_str())
            .json(&serde_json::json!({"name": handle.name}))
            .send()
            .await
            .map_err(|e| BrokerError::Backend(e.to_string()))?;
        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            return Err(BrokerError::NotFound(handle.name.clone()));
        }
        if !resp.status().is_success() {
            return Err(BrokerError::Backend(format!("vault HTTP {}", resp.status())));
        }
        let v: serde_json::Value = resp
            .json()
            .await
            .map_err(|e| BrokerError::Backend(e.to_string()))?;
        v.get("value")
            .and_then(|x| x.as_str())
            .map(|s| Zeroizing::new(s.to_string()))
            .ok_or_else(|| BrokerError::Backend("vault returned no value".into()))
    }

    async fn list_names(&self) -> Result<Vec<String>, BrokerError> {
        let resp = self
            .client
            .get(format!("{}/api/vault/names", self.base_url))
            .bearer_auth(self.token.as_str())
            .send()
            .await
            .map_err(|e| BrokerError::Backend(e.to_string()))?;
        if !resp.status().is_success() {
            return Err(BrokerError::Backend(format!("vault HTTP {}", resp.status())));
        }
        let v: serde_json::Value = resp
            .json()
            .await
            .map_err(|e| BrokerError::Backend(e.to_string()))?;
        Ok(v.get("names")
            .and_then(|n| n.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default())
    }

    async fn health(&self) -> Result<(), BrokerError> {
        let resp = self
            .client
            .get(format!("{}/api/health", self.base_url))
            .timeout(std::time::Duration::from_secs(5))
            .send()
            .await
            .map_err(|e| BrokerError::Backend(e.to_string()))?;
        if resp.status().is_success() {
            Ok(())
        } else {
            Err(BrokerError::Backend("unhealthy".into()))
        }
    }
}

pub struct CompositeBroker {
    brokers: Vec<Arc<dyn SecretBroker>>,
}

impl CompositeBroker {
    pub fn new(brokers: Vec<Arc<dyn SecretBroker>>) -> Self {
        Self { brokers }
    }
}

#[async_trait]
impl SecretBroker for CompositeBroker {
    async fn resolve(&self, handle: &SecretHandle) -> Result<Zeroizing<String>, BrokerError> {
        for b in &self.brokers {
            match b.resolve(handle).await {
                Ok(v) => return Ok(v),
                Err(BrokerError::NotFound(_)) => continue,
                Err(other) => return Err(other),
            }
        }
        Err(BrokerError::NotFound(handle.name.clone()))
    }

    async fn list_names(&self) -> Result<Vec<String>, BrokerError> {
        let mut all = Vec::new();
        for b in &self.brokers {
            if let Ok(mut names) = b.list_names().await {
                all.append(&mut names);
            }
        }
        all.sort();
        all.dedup();
        Ok(all)
    }

    async fn health(&self) -> Result<(), BrokerError> {
        for b in &self.brokers {
            b.health().await?;
        }
        Ok(())
    }
}
