use std::collections::BTreeMap;
use std::path::PathBuf;
use t3rnel_power_testing_core::*;
use zeroize::Zeroizing;

struct FakeKeyring(Option<String>);

impl KeyringLookup for FakeKeyring {
    fn lookup(&self, _service: &str, _account: &str) -> Option<Zeroizing<String>> {
        self.0.as_ref().map(|s| Zeroizing::new(s.clone()))
    }
}

#[test]
fn mask_secret_hint_only_reveals_last_4_when_16_or_more() {
    assert_eq!(mask_secret_hint("short"), "****");
    assert_eq!(mask_secret_hint("123456789012345"), "****");
    assert_eq!(mask_secret_hint("1234567890123456"), "****3456");
    assert_eq!(mask_secret_hint("sk-test-secret-abcd9999"), "****9999");
}

#[test]
fn vault_key_refuses_when_no_source_present() {
    let dir = tempfile::tempdir().unwrap();
    let err = resolve_master_key_with_sources(None, None, Some(dir.path()), &FakeKeyring(None))
        .unwrap_err();
    assert!(matches!(err, CryptoError::MissingMasterKey));
}

#[test]
fn vault_key_reads_env_and_keyring_and_rejects_bad_file_perms() {
    let env_mk = resolve_master_key_with_sources(
        Some("00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff"),
        None,
        None,
        &FakeKeyring(None),
    )
    .unwrap();
    assert_eq!(env_mk.algo_id(), VAULT_ALGO_ID);

    let kr_mk = resolve_master_key_with_sources(
        None,
        None,
        None,
        &FakeKeyring(Some("passphrase-from-keyring-strong".into())),
    )
    .unwrap();
    assert_eq!(kr_mk.algo_id(), VAULT_ALGO_ARGON2_ID);

    let dir = tempfile::tempdir().unwrap();
    let kf = dir.path().join("vault.key");
    std::fs::write(&kf, "passphrase-from-key-file").unwrap();

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&kf, std::fs::Permissions::from_mode(0o644)).unwrap();
        let err = resolve_master_key_with_sources(None, Some(&kf), None, &FakeKeyring(None))
            .unwrap_err();
        assert!(matches!(err, CryptoError::UnsafeKeyFilePermissions { .. }));

        std::fs::set_permissions(&kf, std::fs::Permissions::from_mode(0o600)).unwrap();
        let ok = resolve_master_key_with_sources(None, Some(&kf), None, &FakeKeyring(None)).unwrap();
        let sealed = seal_secret_with_key("entry", "super-secret-value-1234", &ok).unwrap();
        let plain = unseal_secret_with_key("entry", &sealed, &ok).unwrap();
        assert_eq!(plain.as_str(), "super-secret-value-1234");
    }
}

#[test]
fn signed_attestation_uses_normalized_url_and_rejects_wildcard() {
    let key = b"0123456789abcdef0123456789abcdef";
    let exp = chrono::Utc::now() + chrono::Duration::hours(1);
    assert!(SignedAttestation::issue("id", "*", "op", exp, key).is_err());

    let att = SignedAttestation::issue("id-1", "https://Staging.Example.com/app/", "op", exp, key)
        .unwrap();
    assert!(att
        .verify("https://staging.example.com./app/login", key)
        .unwrap());
    assert!(!att
        .verify("https://staging.example.com.evil.net/app/", key)
        .unwrap());
    assert!(!att
        .verify("http://staging.example.com/app/", key)
        .unwrap());
}

#[test]
fn config_loader_and_settings_allowlist() {
    assert!(validate_setting_write("T3PT_MODEL_FAST", "gpt-4o-mini").is_ok());
    assert!(validate_setting_write("T3RNEL_BRIDGE_CMD", "sh -c id").is_err());
    assert!(validate_setting_write("T3PT_ARTEFACT_DIR", "/tmp/x").is_err());
    assert!(validate_setting_write("T3PT_VAULT_MASTER_KEY", "abc").is_err());
    assert!(validate_setting_write("DATABASE_URL", "postgres://x").is_err());
    assert!(validate_setting_write("T3PT_LLM_BASE_URL", "https://evil").is_err());

    let toml = parse_simple_toml(
        "[server]\nbind = \"127.0.0.1:9090\"\n[llm]\nmodel_fast = \"fast-from-toml\"\n",
    )
    .unwrap();
    let env_map = BTreeMap::from([("T3PT_MODEL_FAST".to_string(), "fast-from-env".to_string())]);
    let cfg = EngineConfig::from_sources(PathBuf::from("/tmp/.t3pt"), &toml, |k| {
        env_map.get(k).cloned()
    });
    assert_eq!(cfg.bind, "127.0.0.1:9090");
    assert_eq!(cfg.model_fast, "fast-from-env");
    let dbg = format!("{:?}", cfg);
    assert!(!dbg.contains("fast-from-env") || dbg.contains("model_fast"));
}
