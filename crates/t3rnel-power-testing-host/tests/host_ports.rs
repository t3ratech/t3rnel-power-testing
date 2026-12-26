use t3rnel_power_testing_core::{EngineConfig, HostTier};
use t3rnel_power_testing_store::Store;

#[tokio::test]
async fn tier1_without_gateway_feature_or_unreachable_does_not_silently_fallback() {
    let cfg = EngineConfig {
        host_tier: HostTier::Tier1,
        t3rnel_base_url: Some("http://127.0.0.1:1".into()),
        t3rnel_token: Some("tok".into()),
        llm_api_key: Some("sk-personal-should-never-be-used-in-tier1".into()),
        ..Default::default()
    };

    let store = Store::connect_lazy("postgres://127.0.0.1:1/t3pt_unused").unwrap();
    let res = t3rnel_power_testing_host::resolve_llm(&cfg, &store).await;
    assert!(res.is_err());
}
