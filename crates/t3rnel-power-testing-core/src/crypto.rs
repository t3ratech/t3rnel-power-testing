//! Cryptographic primitives for vault sealing, scope attestations, and hash-chained ledgers:
//! - HKDF-SHA512 for 256-bit keys and OWASP Argon2id + HKDF-SHA512 for passphrases
//! - XChaCha20-Poly1305 AEAD secret vault sealing with entry-name AAD binding
//! - HMAC-SHA512 signed scope attestations with normalized URL matching
//! - SHA-512 hash-chaining helpers for tamper-evident event logs

use argon2::{Algorithm, Argon2, Params, Version};
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use chrono::{DateTime, Utc};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha512};
use std::path::{Path, PathBuf};
use url::Url;
use x25519_dalek::{PublicKey as X25519PublicKey, StaticSecret as X25519StaticSecret};
use zeroize::Zeroizing;

pub type HmacSha512 = Hmac<Sha512>;

pub const VAULT_ALGO_ID: &str = "hkdf-sha512-xchacha20poly1305";
pub const VAULT_ALGO_ARGON2_ID: &str = "argon2id-hkdf-sha512-xchacha20poly1305";
pub const ATTESTATION_ALGO_ID: &str = "hmac-sha512-v1";
pub const SEALED_BOX_ALGO_ID: &str = "x25519-hkdf-sha512-xchacha20poly1305-v1";

#[derive(Debug, thiserror::Error)]
pub enum CryptoError {
    #[error("key derivation failed: {0}")]
    Kdf(String),
    #[error("encryption failed")]
    Encrypt,
    #[error("decryption failed (wrong master key or corrupted envelope)")]
    Decrypt,
    #[error("invalid attestation signature")]
    InvalidAttestation,
    #[error("vault master key missing: provide via OS keyring, 0600 key file, or T3PT_VAULT_MASTER_KEY")]
    MissingMasterKey,
    #[error("unsafe vault key file permissions on {path}: expected mode 0600 or 0400, got {mode:o}")]
    UnsafeKeyFilePermissions { path: String, mode: u32 },
    #[error("failed reading vault key file {path}: {reason}")]
    KeyFileRead { path: String, reason: String },
}

/// Resolved vault master key material, distinguishing high-entropy raw keys from user passphrases.
#[derive(Clone)]
pub enum VaultMasterKey {
    Raw(Zeroizing<[u8; 32]>),
    Passphrase(Zeroizing<Vec<u8>>),
}

impl VaultMasterKey {
    pub fn from_input(input: &str) -> Result<Self, CryptoError> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Err(CryptoError::MissingMasterKey);
        }
        if trimmed.len() == 64 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
            let decoded = hex::decode(trimmed).map_err(|_| CryptoError::MissingMasterKey)?;
            if decoded.len() == 32 {
                let mut arr = [0u8; 32];
                arr.copy_from_slice(&decoded);
                return Ok(Self::Raw(Zeroizing::new(arr)));
            }
        }
        Ok(Self::Passphrase(Zeroizing::new(trimmed.as_bytes().to_vec())))
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, CryptoError> {
        if bytes.is_empty() {
            return Err(CryptoError::MissingMasterKey);
        }
        if bytes.len() == 32 {
            let mut arr = [0u8; 32];
            arr.copy_from_slice(bytes);
            return Ok(Self::Raw(Zeroizing::new(arr)));
        }
        if let Ok(s) = std::str::from_utf8(bytes) {
            return Self::from_input(s);
        }
        Ok(Self::Passphrase(Zeroizing::new(bytes.to_vec())))
    }

    pub fn as_bytes(&self) -> &[u8] {
        match self {
            Self::Raw(k) => &k[..],
            Self::Passphrase(p) => &p[..],
        }
    }

    pub fn algo_id(&self) -> &'static str {
        match self {
            Self::Raw(_) => VAULT_ALGO_ID,
            Self::Passphrase(_) => VAULT_ALGO_ARGON2_ID,
        }
    }
}

impl std::fmt::Debug for VaultMasterKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Raw(_) => f.write_str("VaultMasterKey::Raw([REDACTED])"),
            Self::Passphrase(_) => f.write_str("VaultMasterKey::Passphrase([REDACTED])"),
        }
    }
}

/// Encrypted envelope stored in PostgreSQL or local vault storage.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SealedSecret {
    pub algo: String,
    pub salt_b64: String,
    pub nonce_b64: String,
    pub ciphertext_b64: String,
    pub hint: String,
}

/// Signed operator authorization for hostile actions or production exceptions.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SignedAttestation {
    pub id: String,
    pub algo: String,
    pub scope_pattern: String,
    pub issued_by: String,
    pub issued_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub signature_hex: String,
}

impl SignedAttestation {
    pub fn issue(
        id: impl Into<String>,
        scope_pattern: impl Into<String>,
        issued_by: impl Into<String>,
        expires_at: DateTime<Utc>,
        master_key: &[u8],
    ) -> Result<Self, CryptoError> {
        let scope_pattern = scope_pattern.into();
        if scope_pattern.trim() == "*" || scope_pattern.trim().is_empty() {
            return Err(CryptoError::InvalidAttestation);
        }
        let mut att = Self {
            id: id.into(),
            algo: ATTESTATION_ALGO_ID.to_string(),
            scope_pattern,
            issued_by: issued_by.into(),
            issued_at: Utc::now(),
            expires_at,
            signature_hex: String::new(),
        };
        let signing_key = derive_subkey(master_key, b"attestation-v1", b"t3rnel-power-testing")?;
        let mut mac = <HmacSha512 as Mac>::new_from_slice(&*signing_key)
            .map_err(|_| CryptoError::Kdf("hmac key init".into()))?;
        mac.update(att.canonical_bytes().as_bytes());
        att.signature_hex = hex::encode(mac.finalize().into_bytes());
        Ok(att)
    }

    pub fn verify(&self, target: &str, master_key: &[u8]) -> Result<bool, CryptoError> {
        if Utc::now() > self.expires_at {
            return Ok(false);
        }
        let signing_key = derive_subkey(master_key, b"attestation-v1", b"t3rnel-power-testing")?;
        let mut mac = <HmacSha512 as Mac>::new_from_slice(&*signing_key)
            .map_err(|_| CryptoError::Kdf("hmac key init".into()))?;
        mac.update(self.canonical_bytes().as_bytes());
        let expected =
            hex::decode(&self.signature_hex).map_err(|_| CryptoError::InvalidAttestation)?;
        if mac.verify_slice(&expected).is_err() {
            return Ok(false);
        }
        let pat = self.scope_pattern.trim();
        if pat.is_empty() || pat == "*" {
            return Ok(false);
        }
        Ok(normalized_url_matches(pat, target))
    }

    fn canonical_bytes(&self) -> String {
        format!(
            "{}|{}|{}|{}|{}|{}",
            self.id,
            self.algo,
            self.scope_pattern,
            self.issued_by,
            self.issued_at.to_rfc3339(),
            self.expires_at.to_rfc3339()
        )
    }
}

/// Normalized URL/origin matcher used by attestations and scope checks (no substring matching).
pub fn normalized_url_matches(scope_pattern: &str, target: &str) -> bool {
    let Ok(scope_url) = Url::parse(scope_pattern.trim()) else {
        return false;
    };
    let Ok(target_url) = Url::parse(target.trim()) else {
        return false;
    };
    if scope_url.scheme() != target_url.scheme() {
        return false;
    }
    if !matches!(scope_url.scheme(), "http" | "https") {
        return false;
    }
    if scope_url.port_or_known_default() != target_url.port_or_known_default() {
        return false;
    }
    let Some(scope_host) = normalized_host(&scope_url) else {
        return false;
    };
    let Some(target_host) = normalized_host(&target_url) else {
        return false;
    };
    if scope_host != target_host {
        return false;
    }
    let scope_path = scope_url.path().trim_end_matches('/');
    let target_path = target_url.path().trim_end_matches('/');
    if scope_path.is_empty() {
        return true;
    }
    target_path == scope_path
        || target_path
            .strip_prefix(scope_path)
            .is_some_and(|rest| rest.starts_with('/'))
}

fn normalized_host(u: &Url) -> Option<String> {
    let h = u.host_str()?;
    let trimmed = h.trim_end_matches('.').to_ascii_lowercase();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

/// Derives a 256-bit subkey via HKDF-SHA512.
pub fn derive_subkey(
    ikm: &[u8],
    salt: &[u8],
    info: &[u8],
) -> Result<Zeroizing<[u8; 32]>, CryptoError> {
    let hk = Hkdf::<Sha512>::new(Some(salt), ikm);
    let mut out = Zeroizing::new([0u8; 32]);
    hk.expand(info, &mut *out)
        .map_err(|e| CryptoError::Kdf(e.to_string()))?;
    Ok(out)
}

/// Derives a 256-bit key from a passphrase using strong OWASP Argon2id parameters + HKDF-SHA512.
pub fn derive_passphrase_key(
    passphrase: &[u8],
    salt: &[u8],
    context: &[u8],
) -> Result<Zeroizing<[u8; 32]>, CryptoError> {
    derive_passphrase_key_with_params(passphrase, salt, context, 64 * 1024, 3, 1)
}

fn derive_passphrase_key_with_params(
    passphrase: &[u8],
    salt: &[u8],
    context: &[u8],
    m_cost_kib: u32,
    t_cost: u32,
    p_cost: u32,
) -> Result<Zeroizing<[u8; 32]>, CryptoError> {
    let params = Params::new(m_cost_kib, t_cost, p_cost, Some(32))
        .map_err(|e| CryptoError::Kdf(e.to_string()))?;
    let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut stretched = Zeroizing::new([0u8; 32]);
    argon2
        .hash_password_into(passphrase, salt, &mut *stretched)
        .map_err(|e| CryptoError::Kdf(e.to_string()))?;
    derive_subkey(&*stretched, salt, context)
}

/// Seals a plaintext secret bound to `name` via XChaCha20-Poly1305 AEAD.
/// Raw 256-bit keys use HKDF-SHA512 directly; passphrases use strong Argon2id + HKDF-SHA512.
pub fn seal_secret(
    name: &str,
    plaintext: &str,
    master_secret: &[u8],
) -> Result<SealedSecret, CryptoError> {
    let parsed = VaultMasterKey::from_bytes(master_secret)?;
    seal_secret_with_key(name, plaintext, &parsed)
}

pub fn seal_secret_with_key(
    name: &str,
    plaintext: &str,
    master: &VaultMasterKey,
) -> Result<SealedSecret, CryptoError> {
    let mut salt = [0u8; 16];
    let mut nonce_bytes = [0u8; 24];
    OsRng.fill_bytes(&mut salt);
    OsRng.fill_bytes(&mut nonce_bytes);

    let key = match master {
        VaultMasterKey::Raw(k) => derive_subkey(&k[..], &salt, b"t3pt-vault-xchacha20poly1305")?,
        VaultMasterKey::Passphrase(p) => {
            derive_passphrase_key(&p[..], &salt, b"t3pt-vault-xchacha20poly1305")?
        }
    };
    let cipher = XChaCha20Poly1305::new_from_slice(&*key).map_err(|_| CryptoError::Encrypt)?;
    let ciphertext = cipher
        .encrypt(
            XNonce::from_slice(&nonce_bytes),
            Payload {
                msg: plaintext.as_bytes(),
                aad: name.as_bytes(),
            },
        )
        .map_err(|_| CryptoError::Encrypt)?;

    Ok(SealedSecret {
        algo: master.algo_id().to_string(),
        salt_b64: B64.encode(salt),
        nonce_b64: B64.encode(nonce_bytes),
        ciphertext_b64: B64.encode(ciphertext),
        hint: mask_secret_hint(plaintext),
    })
}

/// Unseals a secret bound to `name`, returning a zeroizing string.
pub fn unseal_secret(
    name: &str,
    sealed: &SealedSecret,
    master_secret: &[u8],
) -> Result<Zeroizing<String>, CryptoError> {
    let parsed = VaultMasterKey::from_bytes(master_secret)?;
    unseal_secret_with_key(name, sealed, &parsed)
}

pub fn unseal_secret_with_key(
    name: &str,
    sealed: &SealedSecret,
    master: &VaultMasterKey,
) -> Result<Zeroizing<String>, CryptoError> {
    let salt = B64
        .decode(&sealed.salt_b64)
        .map_err(|_| CryptoError::Decrypt)?;
    let nonce_bytes = B64
        .decode(&sealed.nonce_b64)
        .map_err(|_| CryptoError::Decrypt)?;
    let ciphertext = B64
        .decode(&sealed.ciphertext_b64)
        .map_err(|_| CryptoError::Decrypt)?;
    if nonce_bytes.len() != 24 {
        return Err(CryptoError::Decrypt);
    }

    let key_candidates: Vec<Zeroizing<[u8; 32]>> = if sealed.algo == VAULT_ALGO_ID {
        vec![derive_subkey(
            master.as_bytes(),
            &salt,
            b"t3pt-vault-xchacha20poly1305",
        )?]
    } else {
        vec![
            derive_passphrase_key(master.as_bytes(), &salt, b"t3pt-vault-xchacha20poly1305")?,
            derive_passphrase_key_with_params(
                master.as_bytes(),
                &salt,
                b"t3pt-vault-xchacha20poly1305",
                16 * 1024,
                2,
                1,
            )?,
        ]
    };

    for key in key_candidates {
        let cipher = XChaCha20Poly1305::new_from_slice(&*key).map_err(|_| CryptoError::Decrypt)?;
        if let Ok(plain_bytes) = cipher.decrypt(
            XNonce::from_slice(&nonce_bytes),
            Payload {
                msg: &ciphertext,
                aad: name.as_bytes(),
            },
        ) {
            let zero_bytes = Zeroizing::new(plain_bytes);
            let plain =
                String::from_utf8(zero_bytes.to_vec()).map_err(|_| CryptoError::Decrypt)?;
            return Ok(Zeroizing::new(plain));
        }
    }
    Err(CryptoError::Decrypt)
}

/// Shows only the last 4 characters when secret length >= 16; otherwise returns `****`.
pub fn mask_secret_hint(secret: &str) -> String {
    let len = secret.chars().count();
    if len < 16 {
        return "****".to_string();
    }
    let suffix: String = secret.chars().skip(len.saturating_sub(4)).collect();
    format!("****{suffix}")
}

/// Computes SHA-512 digest hex for content addressing and integrity verification.
pub fn sha512_hex(bytes: &[u8]) -> String {
    hex::encode(Sha512::digest(bytes))
}

/// Pluggable keyring lookup abstraction so production uses OS tools and tests use a deterministic fake.
pub trait KeyringLookup {
    fn lookup(&self, service: &str, account: &str) -> Option<Zeroizing<String>>;
}

pub struct OsKeyringLookup;

impl KeyringLookup for OsKeyringLookup {
    fn lookup(&self, service: &str, account: &str) -> Option<Zeroizing<String>> {
        #[cfg(target_os = "linux")]
        {
            let out = std::process::Command::new("secret-tool")
                .args(["lookup", "service", service, "account", account])
                .output()
                .ok()?;
            if out.status.success() {
                let val = String::from_utf8(out.stdout).ok()?.trim().to_string();
                if !val.is_empty() {
                    return Some(Zeroizing::new(val));
                }
            }
            None
        }
        #[cfg(target_os = "macos")]
        {
            let out = std::process::Command::new("security")
                .args(["find-generic-password", "-s", service, "-a", account, "-w"])
                .output()
                .ok()?;
            if out.status.success() {
                let val = String::from_utf8(out.stdout).ok()?.trim().to_string();
                if !val.is_empty() {
                    return Some(Zeroizing::new(val));
                }
            }
            None
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            let _ = (service, account);
            None
        }
    }
}

/// Strictly resolves the vault master key from OS keyring, a `0600` key file, or `T3PT_VAULT_MASTER_KEY`.
/// Refuses to start with any hardcoded or database-derived fallback.
pub fn resolve_master_key_strict(home_dir: Option<&Path>) -> Result<VaultMasterKey, CryptoError> {
    resolve_master_key_with_sources(
        std::env::var("T3PT_VAULT_MASTER_KEY").ok().as_deref(),
        std::env::var("T3PT_VAULT_KEY_FILE").ok().as_deref().map(Path::new),
        home_dir,
        &OsKeyringLookup,
    )
}

pub fn resolve_master_key_with_sources(
    env_key: Option<&str>,
    explicit_key_file: Option<&Path>,
    home_dir: Option<&Path>,
    keyring: &dyn KeyringLookup,
) -> Result<VaultMasterKey, CryptoError> {
    if let Some(raw) = env_key {
        if !raw.trim().is_empty() {
            return VaultMasterKey::from_input(raw);
        }
    }

    let key_file_candidate: Option<PathBuf> = explicit_key_file
        .map(|p| p.to_path_buf())
        .or_else(|| home_dir.map(|h| h.join("vault.key")));

    if let Some(path) = key_file_candidate {
        if path.exists() {
            return read_strict_key_file(&path);
        }
    }

    if let Some(kr) = keyring.lookup("t3pt", "vault-master-key") {
        if !kr.trim().is_empty() {
            return VaultMasterKey::from_input(&kr);
        }
    }

    Err(CryptoError::MissingMasterKey)
}

pub fn read_strict_key_file(path: &Path) -> Result<VaultMasterKey, CryptoError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let meta = std::fs::metadata(path).map_err(|e| CryptoError::KeyFileRead {
            path: path.display().to_string(),
            reason: e.to_string(),
        })?;
        let mode = meta.permissions().mode() & 0o777;
        if mode & 0o077 != 0 {
            return Err(CryptoError::UnsafeKeyFilePermissions {
                path: path.display().to_string(),
                mode,
            });
        }
    }
    let content = Zeroizing::new(
        std::fs::read_to_string(path).map_err(|e| CryptoError::KeyFileRead {
            path: path.display().to_string(),
            reason: e.to_string(),
        })?,
    );
    VaultMasterKey::from_input(&content)
}

/// Compares two byte slices in constant time without leaking length differences.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let da = Sha512::digest(a);
    let db = Sha512::digest(b);
    let mut diff = 0u8;
    for (x, y) in da.iter().zip(db.iter()) {
        diff |= x ^ y;
    }
    diff == 0 && a.len() == b.len()
}

/// Generates a fresh Ed25519 keypair returning `(zeroized_signing_key, verifying_key)`.
pub fn generate_ed25519_keypair() -> (Zeroizing<[u8; 32]>, [u8; 32]) {
    let mut sk_bytes = Zeroizing::new([0u8; 32]);
    OsRng.fill_bytes(&mut *sk_bytes);
    let sk = SigningKey::from_bytes(&sk_bytes);
    let pk = sk.verifying_key().to_bytes();
    (sk_bytes, pk)
}

/// Signs arbitrary message bytes with an Ed25519 32-byte private key seed.
pub fn ed25519_sign(signing_key: &[u8; 32], message: &[u8]) -> [u8; 64] {
    let sk = SigningKey::from_bytes(signing_key);
    sk.sign(message).to_bytes()
}

/// Verifies an Ed25519 signature strictly against a 32-byte public key.
pub fn ed25519_verify(verifying_key: &[u8; 32], message: &[u8], signature: &[u8; 64]) -> bool {
    let Ok(vk) = VerifyingKey::from_bytes(verifying_key) else {
        return false;
    };
    let sig = Signature::from_bytes(signature);
    vk.verify_strict(message, &sig).is_ok()
}

/// Generates a fresh X25519 keypair returning `(zeroized_secret_key, public_key)`.
pub fn generate_x25519_keypair() -> (Zeroizing<[u8; 32]>, [u8; 32]) {
    let mut sk_bytes = Zeroizing::new([0u8; 32]);
    OsRng.fill_bytes(&mut *sk_bytes);
    let secret = X25519StaticSecret::from(*sk_bytes);
    let public = X25519PublicKey::from(&secret);
    (sk_bytes, public.to_bytes())
}

/// Asymmetric sealed envelope encrypted to a recipient X25519 public key using XChaCha20-Poly1305.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
pub struct SealedBox {
    pub algo: String,
    pub ephemeral_public_b64: String,
    pub nonce_b64: String,
    pub ciphertext_b64: String,
}

/// Encrypts `plaintext` to `recipient_public` bound to `aad` via ephemeral X25519 + HKDF-SHA512 + XChaCha20-Poly1305.
pub fn seal_box(
    recipient_public: &[u8; 32],
    aad: &[u8],
    plaintext: &[u8],
) -> Result<SealedBox, CryptoError> {
    let mut ephem_bytes = Zeroizing::new([0u8; 32]);
    let mut nonce_bytes = [0u8; 24];
    OsRng.fill_bytes(&mut *ephem_bytes);
    OsRng.fill_bytes(&mut nonce_bytes);

    let ephem_sk = X25519StaticSecret::from(*ephem_bytes);
    let ephem_pk = X25519PublicKey::from(&ephem_sk);
    let shared = Zeroizing::new(
        ephem_sk
            .diffie_hellman(&X25519PublicKey::from(*recipient_public))
            .to_bytes(),
    );
    let key = derive_subkey(&*shared, ephem_pk.as_bytes(), b"t3pt-sealed-box-v1")?;
    let cipher = XChaCha20Poly1305::new_from_slice(&*key).map_err(|_| CryptoError::Encrypt)?;
    let ciphertext = cipher
        .encrypt(
            XNonce::from_slice(&nonce_bytes),
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|_| CryptoError::Encrypt)?;

    Ok(SealedBox {
        algo: SEALED_BOX_ALGO_ID.to_string(),
        ephemeral_public_b64: B64.encode(ephem_pk.as_bytes()),
        nonce_b64: B64.encode(nonce_bytes),
        ciphertext_b64: B64.encode(ciphertext),
    })
}

/// Decrypts a `SealedBox` using `recipient_secret`, validating `aad` and AEAD tag.
pub fn open_box(
    recipient_secret: &[u8; 32],
    aad: &[u8],
    sealed: &SealedBox,
) -> Result<Zeroizing<Vec<u8>>, CryptoError> {
    if sealed.algo != SEALED_BOX_ALGO_ID {
        return Err(CryptoError::Decrypt);
    }
    let ephem_vec = B64
        .decode(&sealed.ephemeral_public_b64)
        .map_err(|_| CryptoError::Decrypt)?;
    let nonce_vec = B64
        .decode(&sealed.nonce_b64)
        .map_err(|_| CryptoError::Decrypt)?;
    let ciphertext = B64
        .decode(&sealed.ciphertext_b64)
        .map_err(|_| CryptoError::Decrypt)?;
    if ephem_vec.len() != 32 || nonce_vec.len() != 24 {
        return Err(CryptoError::Decrypt);
    }
    let mut ephem_arr = [0u8; 32];
    ephem_arr.copy_from_slice(&ephem_vec);

    let recipient_sk = X25519StaticSecret::from(*recipient_secret);
    let shared = Zeroizing::new(
        recipient_sk
            .diffie_hellman(&X25519PublicKey::from(ephem_arr))
            .to_bytes(),
    );
    let key = derive_subkey(&*shared, &ephem_arr, b"t3pt-sealed-box-v1")?;
    let cipher = XChaCha20Poly1305::new_from_slice(&*key).map_err(|_| CryptoError::Decrypt)?;
    let plain = cipher
        .decrypt(
            XNonce::from_slice(&nonce_vec),
            Payload {
                msg: &ciphertext,
                aad,
            },
        )
        .map_err(|_| CryptoError::Decrypt)?;
    Ok(Zeroizing::new(plain))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constant_time_eq_handles_equal_different_and_lengths() {
        assert!(constant_time_eq(b"secret-token-123", b"secret-token-123"));
        assert!(!constant_time_eq(b"secret-token-123", b"secret-token-124"));
        assert!(!constant_time_eq(b"secret-token", b"secret-token-123"));
        assert!(constant_time_eq(b"", b""));
    }

    #[test]
    fn x25519_sealed_box_round_trips_and_rejects_wrong_key_or_aad() {
        let (sk, pk) = generate_x25519_keypair();
        let (wrong_sk, _) = generate_x25519_keypair();
        let payload = br#"{"finding":"db-truth-mismatch","severity":"critical"}"#;

        let boxed = seal_box(&pk, b"run:01/job:02", payload).expect("seal box");
        let plain = open_box(&sk, b"run:01/job:02", &boxed).expect("open box");
        assert_eq!(&*plain, payload);

        assert!(open_box(&wrong_sk, b"run:01/job:02", &boxed).is_err());
        assert!(open_box(&sk, b"run:01/job:wrong", &boxed).is_err());
    }
}

