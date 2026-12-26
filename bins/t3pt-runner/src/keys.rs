//! The key formats the service exchanges: PEM on the wire, 32 raw bytes in here.

use anyhow::{bail, Context, Result};
use base64::{
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    Engine as _,
};
use serde::{Deserialize, Serialize};
use t3rnel_power_testing_core::{open_box, seal_box, SealedBox};
use zeroize::Zeroizing;

/// The fixed DER bytes in front of the 32 key bytes.
const ED25519_PUBLIC: [u8; 12] = [0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00];
const X25519_PUBLIC: [u8; 12] = [0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x6e, 0x03, 0x21, 0x00];
const X25519_PRIVATE: [u8; 16] = [
    0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x6e, 0x04, 0x22, 0x04, 0x20,
];

fn to_pem(label: &str, prefix: &[u8], key: &[u8; 32]) -> String {
    let der = [prefix, key].concat();
    format!("-----BEGIN {label}-----\n{}\n-----END {label}-----\n", STANDARD.encode(der))
}

fn from_pem(pem: &str, prefix: &[u8], what: &str) -> Result<Zeroizing<[u8; 32]>> {
    let body: Zeroizing<String> = Zeroizing::new(pem.lines().filter(|l| !l.starts_with("-----")).map(str::trim).collect());
    let der = Zeroizing::new(STANDARD.decode(body.as_bytes()).with_context(|| format!("{what} is not PEM"))?);
    match der.strip_prefix(prefix) {
        Some(key) if key.len() == 32 => {
            let mut out = Zeroizing::new([0u8; 32]);
            out.copy_from_slice(key);
            Ok(out)
        }
        _ => bail!("{what} is not the expected kind of key"),
    }
}

pub fn ed25519_public_pem(key: &[u8; 32]) -> String {
    to_pem("PUBLIC KEY", &ED25519_PUBLIC, key)
}

fn result_context(project_id: &str) -> Vec<u8> {
    format!("t3pt-result-v1:{project_id}").into_bytes()
}

/// Seals a report so that only the holder of the project's recovery key can read it.
pub fn seal_for_project(project_public_pem: &str, project_id: &str, report: &[u8]) -> Result<String> {
    let public = from_pem(project_public_pem, &X25519_PUBLIC, "the project key")?;
    let sealed = seal_box(&public, &result_context(project_id), report)?;
    Ok(serde_json::to_string(&sealed)?)
}

/// What the portal shows once when a project is created.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryKey {
    pub project_id: String,
    pub private_key_pem: Zeroizing<String>,
}

impl RecoveryKey {
    pub fn parse(text: &str) -> Result<Self> {
        let json = Zeroizing::new(
            URL_SAFE_NO_PAD
                .decode(text.trim().trim_end_matches('='))
                .context("this is not a recovery key from the portal")?,
        );
        serde_json::from_slice(&json).context("this is not a recovery key from the portal")
    }

    pub fn open(&self, sealed_json: &str) -> Result<Zeroizing<Vec<u8>>> {
        let sealed: SealedBox = serde_json::from_str(sealed_json).context("this is not a sealed result")?;
        let secret = from_pem(&self.private_key_pem, &X25519_PRIVATE, "the recovery key")?;
        open_box(&secret, &result_context(&self.project_id), &sealed)
            .context("the recovery key does not open this result; it belongs to another project")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use t3rnel_power_testing_core::generate_x25519_keypair;

    fn recovery_key(project_id: &str, secret: &[u8; 32]) -> String {
        URL_SAFE_NO_PAD.encode(
            serde_json::json!({
                "projectId": project_id,
                "privateKeyPem": to_pem("PRIVATE KEY", &X25519_PRIVATE, secret),
                "publicKeyPem": "not needed to open a result",
            })
            .to_string(),
        )
    }

    #[test]
    fn only_the_projects_recovery_key_opens_a_result() {
        let (secret, public) = generate_x25519_keypair();
        let sealed = seal_for_project(&to_pem("PUBLIC KEY", &X25519_PUBLIC, &public), "p1", b"report").unwrap();
        assert!(!sealed.contains("report"));
        assert_eq!(&**RecoveryKey::parse(&recovery_key("p1", &secret)).unwrap().open(&sealed).unwrap(), b"report");
        assert!(RecoveryKey::parse(&recovery_key("p2", &secret)).unwrap().open(&sealed).is_err());
        let (other, _) = generate_x25519_keypair();
        assert!(RecoveryKey::parse(&recovery_key("p1", &other)).unwrap().open(&sealed).is_err());
    }

    #[test]
    fn a_signing_key_is_refused_as_a_project_key() {
        let err = seal_for_project(&ed25519_public_pem(&[7; 32]), "p1", b"x").unwrap_err();
        assert!(err.to_string().contains("not the expected kind of key"));
    }
}
