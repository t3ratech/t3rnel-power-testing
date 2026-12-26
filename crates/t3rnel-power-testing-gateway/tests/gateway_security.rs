use chrono::{Duration, Utc};
use std::net::IpAddr;
use std::sync::Arc;
use t3rnel_power_testing_core::*;
use t3rnel_power_testing_gateway::*;

#[tokio::test]
async fn vault_roundtrip_and_normalized_attestation() {
    let master_bytes = b"test-master-key-passphrase-strong-256bit";
    let master = VaultMasterKey::from_bytes(master_bytes).unwrap();
    let sealed = seal_secret("api_key", "super-secret-value-12345", master_bytes).unwrap();
    assert_eq!(sealed.algo, VAULT_ALGO_ARGON2_ID);

    let plain = unseal_secret("api_key", &sealed, master_bytes).unwrap();
    assert_eq!(plain.as_str(), "super-secret-value-12345");
    assert!(unseal_secret("wrong_name", &sealed, master_bytes).is_err());

    let att = SignedAttestation::issue(
        "att-1",
        "https://staging.example.com/api",
        "sec-lead",
        Utc::now() + Duration::hours(1),
        master.as_bytes(),
    )
    .unwrap();
    assert!(att
        .verify("https://staging.example.com/api/v1", master.as_bytes())
        .unwrap());
    assert!(!att
        .verify("https://staging.example.com.evil.com/api", master.as_bytes())
        .unwrap());
    assert!(!att
        .verify("https://other.example.com/api", master.as_bytes())
        .unwrap());
    assert!(SignedAttestation::issue(
        "att-bad",
        "*",
        "sec-lead",
        Utc::now() + Duration::hours(1),
        master.as_bytes()
    )
    .is_err());
}

#[tokio::test]
async fn gateway_blocks_ssrf_empty_scope_and_redacts() {
    let empty_policy = CompiledPolicy::compile(GatewayPolicy::baseline(vec![], vec![]));
    assert!(!empty_policy.in_scope("https://app.example.com/login"));

    let policy = GatewayPolicy::baseline(
        vec!["https://app.example.com/*".into()],
        vec!["https://app.example.com/billing/cancel".into()],
    );
    let secrets: Arc<dyn SecretBroker> = Arc::new(EnvBroker::new());
    let gw = Gateway::new(CompiledPolicy::compile(policy), secrets);

    let ssrf_req = ActionRequest {
        agent: AgentRole::Actor,
        agent_instance: None,
        run_id: RunId::new(),
        context_id: None,
        surface: None,
        env: EnvironmentTag::Staging,
        class: ActionClass::Read,
        tool: "fetch_url".into(),
        target: "http://169.254.169.254/latest/meta-data/".into(),
        params: serde_json::json!({}),
        secret_refs: vec![],
        attestation: None,
    };
    assert!(!gw.check(&ssrf_req).await.allow);

    // Subdomain/domain-suffix lookalike bypass attempt
    let bypass_req = ActionRequest {
        target: "https://app.example.com.evil.com/login".into(),
        ..ssrf_req.clone()
    };
    assert!(!gw.check(&bypass_req).await.allow);

    // IPv4-mapped IPv6 SSRF attempt
    let mapped_v6: IpAddr = "::ffff:10.0.0.1".parse().unwrap();
    assert!(check_ip_allowed(mapped_v6, EnvironmentTag::Staging, true).is_err());

    // Secret leak in params is blocked with hashed/redacted reason (no raw secret leak)
    let leak_token = "sk-proj-1234567890abcdefghijklmnop";
    let leak_req = ActionRequest {
        target: "https://app.example.com/login".into(),
        params: serde_json::json!({ "token": leak_token }),
        ..ssrf_req.clone()
    };
    let d2 = gw.check(&leak_req).await;
    assert!(!d2.allow);
    let reason = d2.reason.unwrap_or_default();
    assert!(!reason.contains(leak_token));
    assert!(reason.contains("sha:"));

    let deny_req = ActionRequest {
        target: "https://app.example.com/billing/cancel".into(),
        params: serde_json::json!({}),
        ..ssrf_req
    };
    assert!(!gw.check(&deny_req).await.allow);
}

/// A verified-domain attestation held by the gateway authorises hostile actions on that
/// domain only; without one (or for another host) the policy refuses them.
#[tokio::test]
async fn gateway_attaches_held_attestation_to_hostile_requests_in_its_scope() {
    let master_bytes = b"test-master-key-passphrase-strong-256bit";
    let master = VaultMasterKey::from_bytes(master_bytes).unwrap();
    let att = SignedAttestation::issue(
        "att-proof-1",
        "https://app.example.com",
        "operator",
        Utc::now() + Duration::hours(1),
        master.as_bytes(),
    )
    .unwrap();
    let hostile = |target: &str| ActionRequest {
        agent: AgentRole::RedTeam,
        agent_instance: None,
        run_id: RunId::new(),
        context_id: None,
        surface: None,
        env: EnvironmentTag::Staging,
        class: ActionClass::Hostile,
        tool: "fetch_url".into(),
        target: target.into(),
        params: serde_json::json!({"method": "POST"}),
        secret_refs: vec![],
        attestation: None,
    };
    let policy = || {
        CompiledPolicy::compile(GatewayPolicy::baseline(
            vec!["https://app.example.com/*".into(), "https://other.example.com/*".into()],
            vec![],
        ))
    };
    let attestation_denial = |d: &Decision| {
        d.reason
            .as_deref()
            .is_some_and(|r| r.contains("signed scope attestation"))
    };

    let bare = Gateway::new(policy(), Arc::new(EnvBroker::new())).with_master_key(master.clone());
    let d = bare.check(&hostile("https://app.example.com/api/v1/jobs")).await;
    assert!(!d.allow && attestation_denial(&d), "no attestation held: {d:?}");

    let gw = Gateway::new(policy(), Arc::new(EnvBroker::new()))
        .with_master_key(master)
        .with_attestations(vec![att]);
    let d = gw.check(&hostile("https://app.example.com/api/v1/jobs")).await;
    assert!(!attestation_denial(&d), "held attestation must be attached: {d:?}");
    let d = gw.check(&hostile("https://other.example.com/api")).await;
    assert!(!d.allow && attestation_denial(&d), "attestation must not cover another host: {d:?}");
}
