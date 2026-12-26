//! Role-aware model router with budget enforcement.

use crate::provider::*;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;
use t3rnel_power_testing_core::{AgentRole, Budget, ModelTier, Usage};
use tokio::sync::Mutex;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RouteTable {
    #[serde(default)]
    pub tier_models: BTreeMap<String, String>,
    #[serde(default)]
    pub role_models: BTreeMap<String, String>,
    #[serde(default)]
    pub role_budgets: BTreeMap<String, Budget>,
}

impl RouteTable {
    pub fn model_for(&self, role: AgentRole, tier: ModelTier) -> Option<String> {
        self.role_models
            .get(role.as_str())
            .cloned()
            .or_else(|| self.tier_models.get(tier_key(tier)).cloned())
    }

    pub fn budget_for(&self, role: AgentRole) -> Option<Budget> {
        self.role_budgets.get(role.as_str()).cloned()
    }
}

fn tier_key(t: ModelTier) -> &'static str {
    match t {
        ModelTier::Fast => "fast",
        ModelTier::Reasoning => "reasoning",
        ModelTier::VisionReasoning => "vision_reasoning",
    }
}

#[derive(Debug)]
pub struct BudgetGuard {
    role: AgentRole,
    budget: Budget,
    usage: Mutex<Usage>,
}

impl BudgetGuard {
    pub fn new(role: AgentRole, budget: Budget) -> Self {
        Self {
            role,
            budget,
            usage: Mutex::new(Usage {
                started_at: Some(chrono::Utc::now()),
                ..Default::default()
            }),
        }
    }

    pub async fn record(&self, usage: &Usage) -> Result<(), crate::provider::LlmError> {
        let mut u = self.usage.lock().await;
        u.tokens_in += usage.tokens_in;
        u.tokens_out += usage.tokens_out;
        u.requests += usage.requests.max(1);
        u.cost_usd += usage.cost_usd;
        if let Some(which) = u.exceeded(&self.budget) {
            return Err(crate::provider::LlmError::Provider(format!(
                "budget exceeded for {}: {}",
                self.role.as_str(),
                which
            )));
        }
        Ok(())
    }

    pub async fn snapshot(&self) -> Usage {
        self.usage.lock().await.clone()
    }

    pub fn role(&self) -> AgentRole {
        self.role
    }
}

pub struct RoutedProvider {
    inner: Arc<dyn LlmProvider>,
    routes: RouteTable,
    guards: Mutex<BTreeMap<String, Arc<BudgetGuard>>>,
}

impl RoutedProvider {
    pub fn new(inner: Arc<dyn LlmProvider>, routes: RouteTable) -> Self {
        Self {
            inner,
            routes,
            guards: Mutex::new(BTreeMap::new()),
        }
    }

    fn guard_for(&self, role: AgentRole) -> Arc<BudgetGuard> {
        let budget = self.routes.budget_for(role).unwrap_or_default();
        Arc::new(BudgetGuard::new(role, budget))
    }

    pub async fn chat_as(
        &self,
        role: AgentRole,
        mut req: ChatRequest,
    ) -> Result<ChatResponse, crate::provider::LlmError> {
        if let Some(model) = self.routes.model_for(role, req.tier) {
            req.hints.insert("model".into(), model);
        }
        req.hints.insert("role".into(), role.as_str().into());
        let guard = {
            let mut g = self.guards.lock().await;
            g.entry(role.as_str().to_string())
                .or_insert_with(|| self.guard_for(role))
                .clone()
        };
        let resp = self.inner.chat(req).await?;
        guard.record(&resp.usage).await?;
        Ok(resp)
    }

    pub fn inner(&self) -> &Arc<dyn LlmProvider> {
        &self.inner
    }

    pub async fn usage_snapshot(&self, role: AgentRole) -> Option<Usage> {
        let g = self.guards.lock().await;
        if let Some(guard) = g.get(role.as_str()).cloned() {
            drop(g);
            Some(guard.snapshot().await)
        } else {
            None
        }
    }
}
