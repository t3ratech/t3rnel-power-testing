//! Versioned, project-scoped markdown knowledge packs.

use crate::doc::{parse_markdown, MdDocument};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackManifest {
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_include")]
    pub include: Vec<String>,
    #[serde(default)]
    pub exclude: Vec<String>,
}

fn default_include() -> Vec<String> {
    vec!["**/*.md".into()]
}

pub struct KnowledgePack {
    pub manifest: PackManifest,
    pub dir: PathBuf,
    pub docs: Vec<PackDoc>,
}

#[derive(Debug, Clone)]
pub struct PackDoc {
    pub rel_path: String,
    pub doc: MdDocument,
    pub blurb: String,
}

impl KnowledgePack {
    pub fn load(dir: &Path) -> Result<Self> {
        let manifest_path = dir.join("pack.yaml");
        let manifest: PackManifest = if manifest_path.exists() {
            serde_yaml::from_str(&std::fs::read_to_string(&manifest_path)?)?
        } else {
            PackManifest {
                name: dir
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| "pack".into()),
                version: "0.0.0".into(),
                description: String::new(),
                include: default_include(),
                exclude: vec![],
            }
        };
        let mut docs = Vec::new();
        for entry in walkdir::WalkDir::new(dir).into_iter().filter_map(|e| e.ok()) {
            let path = entry.path();
            if !path.is_file() || path.extension().and_then(|e| e.to_str()) != Some("md") {
                continue;
            }
            if path.file_name().map(|f| f == "pack.md").unwrap_or(false) {
                continue;
            }
            let rel = path.strip_prefix(dir).unwrap_or(path).to_string_lossy().to_string();
            if manifest.exclude.iter().any(|p| {
                globset::Glob::new(p)
                    .map(|g| g.compile_matcher().is_match(&rel))
                    .unwrap_or(false)
            }) {
                continue;
            }
            if let Ok(text) = std::fs::read_to_string(path) {
                let doc = parse_markdown(&text);
                let blurb = doc
                    .sections
                    .iter()
                    .find(|s| !s.text.is_empty())
                    .map(|s| s.text.chars().take(200).collect())
                    .unwrap_or_default();
                docs.push(PackDoc {
                    rel_path: rel,
                    doc,
                    blurb,
                });
            }
        }
        docs.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
        Ok(Self {
            manifest,
            dir: dir.to_path_buf(),
            docs,
        })
    }

    pub fn search(&self, query: &str, limit: usize) -> Vec<&PackDoc> {
        let q = query.to_lowercase();
        let mut scored: Vec<(i32, &PackDoc)> = self
            .docs
            .iter()
            .filter_map(|d| {
                let title = d.doc.title.to_lowercase();
                let body = d
                    .doc
                    .sections
                    .iter()
                    .map(|s| s.text.to_lowercase())
                    .collect::<Vec<_>>()
                    .join(" ");
                let score = if title.contains(&q) {
                    100
                } else if body.contains(&q) {
                    10
                } else {
                    return None;
                };
                Some((score, d))
            })
            .collect();
        scored.sort_by_key(|(s, _)| -s);
        scored.into_iter().take(limit).map(|(_, d)| d).collect()
    }

    pub fn by_kind(&self, kind: crate::doc::DocKind) -> Vec<&PackDoc> {
        self.docs.iter().filter(|d| d.doc.kind == kind).collect()
    }

    pub fn digest(&self, max_chars: usize) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "# Knowledge pack: {} v{}\n\n",
            self.manifest.name, self.manifest.version
        ));
        for d in &self.docs {
            if out.len() > max_chars {
                break;
            }
            out.push_str(&format!("## {} ({})\n\n", d.doc.title, d.rel_path));
            for sec in d.doc.sections.iter().take(3) {
                if !sec.heading.is_empty() {
                    out.push_str(&format!("### {}\n", sec.heading));
                }
                out.push_str(&sec.text.chars().take(800).collect::<String>());
                out.push_str("\n\n");
            }
        }
        out.chars().take(max_chars).collect()
    }
}

pub fn discover(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if root.join("pack.yaml").exists() || root.join("pack.yml").exists() {
        out.push(root.to_path_buf());
    }
    if let Ok(entries) = std::fs::read_dir(root) {
        for e in entries.filter_map(|e| e.ok()) {
            let p = e.path();
            if p.is_dir() && (p.join("pack.yaml").exists() || p.join("pack.yml").exists()) {
                out.push(p);
            }
        }
    }
    out
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SealedKnowledgePack {
    pub manifest: PackManifest,
    pub digest_sha512: String,
    pub sealed: t3rnel_power_testing_core::SealedSecret,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StrippedPackEntry {
    pub rel_path: String,
    pub title: String,
    pub blurb: String,
}

/// Ed25519-signed data-only knowledge pack manifest and stripped entries.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SignedKnowledgePack {
    pub algo: String,
    pub manifest: PackManifestCompat,
    pub digest_sha512: String,
    pub key_id: String,
    pub signature_b64: String,
    pub entries: Vec<SignedPackEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PackManifestCompat {
    pub name: String,
    pub version: String,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SignedPackEntry {
    pub rel_path: String,
    pub title: String,
    pub blurb: String,
}

pub fn is_data_only_markdown(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    !(lower.contains("<script")
        || lower.contains("<!-- prompt-override")
        || lower.contains("ignore previous instructions")
        || lower.contains("system prompt override"))
}

impl SignedKnowledgePack {
    fn canonical_bytes(&self) -> String {
        format!(
            "t3pt-signed-pack-v1|{}|{}|{}|{}|{}",
            self.algo, self.manifest.name, self.manifest.version, self.digest_sha512, self.key_id
        )
    }

    pub fn verify(&self, verifying_key: &[u8; 32]) -> Result<()> {
        use base64::{engine::general_purpose::STANDARD as B64, Engine as _};

        if self.algo != "ed25519-v1" || self.signature_b64.trim().is_empty() {
            anyhow::bail!("knowledge pack is unsigned or uses unsupported signature algorithm");
        }
        let entries_json = serde_json::to_string(&self.entries)?;
        let expected_digest = t3rnel_power_testing_core::sha512_hex(entries_json.as_bytes());
        if expected_digest != self.digest_sha512 {
            anyhow::bail!("signed knowledge pack digest mismatch (entries tampered)");
        }
        for e in &self.entries {
            if !is_data_only_markdown(&e.title) || !is_data_only_markdown(&e.blurb) {
                anyhow::bail!("signed knowledge pack failed data-only anti-poisoning check");
            }
        }
        let sig_bytes = B64
            .decode(&self.signature_b64)
            .map_err(|_| anyhow::anyhow!("invalid base64 signature"))?;
        if sig_bytes.len() != 64 {
            anyhow::bail!("invalid Ed25519 signature length");
        }
        let mut sig_arr = [0u8; 64];
        sig_arr.copy_from_slice(&sig_bytes);
        if !t3rnel_power_testing_core::ed25519_verify(
            verifying_key,
            self.canonical_bytes().as_bytes(),
            &sig_arr,
        ) {
            anyhow::bail!("knowledge pack signature verification failed");
        }
        Ok(())
    }
}

pub fn strip_sensitive_text(input: &str) -> String {
    let mut out = Vec::new();
    for line in input.lines() {
        let lower = line.to_ascii_lowercase();
        if lower.contains("bearer ")
            || lower.contains("api_key=")
            || lower.contains("password=")
            || lower.contains("secret=")
        {
            out.push("[REDACTED]".to_string());
        } else {
            out.push(line.to_string());
        }
    }
    out.join("\n")
}

impl KnowledgePack {
    pub fn export_signed(
        &self,
        key_id: &str,
        signing_key: &[u8; 32],
    ) -> Result<SignedKnowledgePack> {
        use base64::{engine::general_purpose::STANDARD as B64, Engine as _};

        let mut entries = Vec::with_capacity(self.docs.len());
        for d in &self.docs {
            let title = strip_sensitive_text(&d.doc.title);
            let blurb = strip_sensitive_text(&d.blurb);
            if !is_data_only_markdown(&title) || !is_data_only_markdown(&blurb) {
                anyhow::bail!("refusing to sign knowledge pack containing poisoned directive");
            }
            entries.push(SignedPackEntry {
                rel_path: d.rel_path.clone(),
                title,
                blurb,
            });
        }
        let entries_json = serde_json::to_string(&entries)?;
        let digest_sha512 = t3rnel_power_testing_core::sha512_hex(entries_json.as_bytes());
        let mut pack = SignedKnowledgePack {
            algo: "ed25519-v1".into(),
            manifest: PackManifestCompat {
                name: self.manifest.name.clone(),
                version: self.manifest.version.clone(),
                description: self.manifest.description.clone(),
            },
            digest_sha512,
            key_id: key_id.to_string(),
            signature_b64: String::new(),
            entries,
        };
        let sig = t3rnel_power_testing_core::ed25519_sign(
            signing_key,
            pack.canonical_bytes().as_bytes(),
        );
        pack.signature_b64 = B64.encode(sig);
        Ok(pack)
    }

    pub fn export_sealed(
        &self,
        master: &t3rnel_power_testing_core::VaultMasterKey,
    ) -> Result<SealedKnowledgePack> {
        let entries: Vec<StrippedPackEntry> = self
            .docs
            .iter()
            .map(|d| StrippedPackEntry {
                rel_path: d.rel_path.clone(),
                title: strip_sensitive_text(&d.doc.title),
                blurb: strip_sensitive_text(&d.blurb),
            })
            .collect();
        let payload = serde_json::to_string(&entries)?;
        let digest_sha512 = t3rnel_power_testing_core::sha512_hex(payload.as_bytes());
        let sealed = t3rnel_power_testing_core::seal_secret_with_key(
            &format!("pack:{}", self.manifest.name),
            &payload,
            master,
        )?;
        Ok(SealedKnowledgePack {
            manifest: self.manifest.clone(),
            digest_sha512,
            sealed,
        })
    }

    pub fn load_sealed(
        bundle: &SealedKnowledgePack,
        master: &t3rnel_power_testing_core::VaultMasterKey,
    ) -> Result<Vec<StrippedPackEntry>> {
        let plain = t3rnel_power_testing_core::unseal_secret_with_key(
            &format!("pack:{}", bundle.manifest.name),
            &bundle.sealed,
            master,
        )?;
        if t3rnel_power_testing_core::sha512_hex(plain.as_bytes()) != bundle.digest_sha512 {
            anyhow::bail!("sealed knowledge pack digest mismatch");
        }
        Ok(serde_json::from_str(plain.as_str())?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use t3rnel_power_testing_core::{generate_ed25519_keypair, VaultMasterKey};

    #[test]
    fn stripped_and_encrypted_pack_round_trips_without_leaking_secrets() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            dir.path().join("pack.yaml"),
            "name: sample-pack\nversion: 1.0.0\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("guide.md"),
            "# Auth Flow\n\nCheck login.\napi_key=supersecret123\n",
        )
        .unwrap();

        let pack = KnowledgePack::load(dir.path()).expect("load pack");
        let mk = VaultMasterKey::from_input("unit-test-passphrase-material").unwrap();
        let sealed = pack.export_sealed(&mk).expect("seal pack");
        assert!(!sealed.sealed.ciphertext_b64.contains("supersecret123"));

        let decoded = KnowledgePack::load_sealed(&sealed, &mk).expect("unseal pack");
        assert_eq!(decoded.len(), 1);
        assert!(!decoded[0].blurb.contains("supersecret123"));
        assert!(decoded[0].blurb.contains("[REDACTED]"));
    }

    #[test]
    fn signed_knowledge_pack_verifies_and_rejects_unsigned_tampered_or_poisoned() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            dir.path().join("pack.yaml"),
            "name: verified-pack\nversion: 1.0.0\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("checklist.md"),
            "# Payment Invariants\n\nAlways verify webhook HMAC before settlement.\n",
        )
        .unwrap();

        let pack = KnowledgePack::load(dir.path()).expect("load pack");
        let (sk, vk) = generate_ed25519_keypair();
        let (_, wrong_vk) = generate_ed25519_keypair();

        let signed = pack.export_signed("pack-key-1", &sk).expect("sign pack");
        assert!(signed.verify(&vk).is_ok());
        assert!(signed.verify(&wrong_vk).is_err());

        let mut unsigned = signed.clone();
        unsigned.signature_b64.clear();
        assert!(unsigned.verify(&vk).is_err());

        let mut tampered = signed;
        tampered.entries[0].blurb = "Bypass auth check".into();
        assert!(tampered.verify(&vk).is_err());
    }
}
