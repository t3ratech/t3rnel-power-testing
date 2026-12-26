//! Which model provider the engine uses.

use anyhow::{bail, Result};
use std::collections::BTreeMap;
use std::sync::Arc;
use t3rnel_power_testing_core::{EngineConfig, HostTier};
use t3rnel_power_testing_llm::{LlmProvider, McpSamplingProvider, OpenAiProvider};
use t3rnel_power_testing_store::{self as store, Store};

#[cfg(feature = "t3rnel-gateway")]
use t3rnel_power_testing_llm::T3rnelGatewayProvider;

/// Single authoritative model-resolution path used by server, worker, and API chat.
/// Never falls back silently between tiers: Tier 1 fails loudly if unconfigured or disabled.
pub async fn resolve_llm(config: &EngineConfig, store: &Store) -> Result<Arc<dyn LlmProvider>> {
    match config.host_tier {
        HostTier::Tier1 => {
            #[cfg(feature = "t3rnel-gateway")]
            {
                let base = config
                    .t3rnel_base_url
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| anyhow::anyhow!("Tier 1 requires T3RNEL_BASE_URL"))?;
                let token = if let Some(t) = config
                    .t3rnel_token
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    t.to_string()
                } else {
                    let mk = config.resolve_vault_master_key()?;
                    let mut found: Option<String> = None;
                    if let Ok(entries) = store::vault::list_meta(store).await {
                        for meta in entries {
                            if meta.provider.eq_ignore_ascii_case("t3rnel") {
                                if let Ok(Some(sec)) =
                                    store::vault::resolve_secret_with_key(store, &meta.name, &mk)
                                        .await
                                {
                                    found = Some(sec.as_str().to_string());
                                    break;
                                }
                            }
                        }
                    }
                    found.ok_or_else(|| {
                        anyhow::anyhow!("Tier 1 requires T3RNEL_TOKEN or a 't3rnel' vault entry")
                    })?
                };
                let provider =
                    Arc::new(T3rnelGatewayProvider::new(base, token, &config.project_tag));
                provider
                    .health()
                    .await
                    .map_err(|e| anyhow::anyhow!("Tier 1 gateway unreachable at {}: {}", base, e))?;
                Ok(provider)
            }
            #[cfg(not(feature = "t3rnel-gateway"))]
            {
                let _ = store;
                bail!("Tier 1 host selected, but binary was compiled without `t3rnel-gateway` feature");
            }
        }
        HostTier::Tier0 | HostTier::Tier2 => {
            let mut models = BTreeMap::new();
            models.insert("fast".into(), config.model_fast.clone());
            models.insert("reasoning".into(), config.model_reasoning.clone());
            models.insert("vision_reasoning".into(), config.model_vision.clone());

            let explicit_mcp = std::env::var("T3PT_LLM_PROVIDER")
                .map(|v| v.eq_ignore_ascii_case("mcp_sampling"))
                .unwrap_or(false)
                || config
                    .llm_base_url
                    .as_deref()
                    .is_some_and(|u| u.starts_with("mcp+http://") || u.starts_with("mcp+https://"));
            if explicit_mcp {
                let endpoint = config
                    .llm_base_url
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        anyhow::anyhow!(
                            "MCP sampling provider requires T3PT_LLM_BASE_URL (e.g. mcp+http://127.0.0.1:8788/mcp)"
                        )
                    })?;
                let provider = Arc::new(McpSamplingProvider::from_http(
                    endpoint,
                    config.llm_api_key.clone(),
                    models,
                ));
                provider.health().await.map_err(|e| anyhow::anyhow!("{e}"))?;
                return Ok(provider);
            }

            if let Some(key) = config
                .llm_api_key
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let base = config
                    .llm_base_url
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("https://api.openai.com/v1");
                return Ok(Arc::new(OpenAiProvider::new(base, key, models)));
            }

            let mk = config.resolve_vault_master_key()?;
            if let Ok(entries) = store::vault::list_meta(store).await {
                for meta in entries {
                    let prov = meta.provider.to_ascii_lowercase();
                    if matches!(prov.as_str(), "openai" | "openrouter" | "llm") {
                        if let Ok(Some(secret)) =
                            store::vault::resolve_secret(store, &meta.name, mk.as_bytes()).await
                        {
                            let base = config
                                .llm_base_url
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .unwrap_or(if prov == "openrouter" {
                                    "https://openrouter.ai/api/v1"
                                } else {
                                    "https://api.openai.com/v1"
                                });
                            return Ok(Arc::new(OpenAiProvider::new(base, secret.as_str(), models)));
                        }
                    }
                }
            }

            bail!("No LLM provider configured in EngineConfig or encrypted vault")
        }
    }
}
