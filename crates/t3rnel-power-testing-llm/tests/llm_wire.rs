use std::collections::BTreeMap;
use t3rnel_power_testing_core::{AgentRole, ModelTier};
use t3rnel_power_testing_llm::{OpenAiProvider, RouteTable};

#[test]
fn openai_provider_debug_redacts_api_key() {
    let p = OpenAiProvider::new(
        "https://api.example.invalid/v1",
        "sk-secret-value-should-never-appear",
        BTreeMap::new(),
    );
    let dbg = format!("{:?}", p);
    assert!(!dbg.contains("sk-secret-value-should-never-appear"));
    assert!(dbg.contains("[REDACTED]"));
}

#[test]
fn route_table_prefers_role_over_tier() {
    let mut rt = RouteTable::default();
    rt.tier_models.insert("fast".into(), "tier-fast".into());
    rt.role_models.insert("judge".into(), "judge-specific".into());
    assert_eq!(
        rt.model_for(AgentRole::Judge, ModelTier::Fast).as_deref(),
        Some("judge-specific")
    );
    assert_eq!(
        rt.model_for(AgentRole::Actor, ModelTier::Fast).as_deref(),
        Some("tier-fast")
    );
}
