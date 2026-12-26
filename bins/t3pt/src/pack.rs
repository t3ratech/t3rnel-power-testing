//! `t3pt pack`: installs a pack bought or downloaded from the marketplace.
//!
//! The file holds the exact text that was signed, its SHA-512 and the signature. Nothing is written before all
//! three agree, and a pack can only write Markdown files inside its own folder.

use anyhow::{bail, Context, Result};
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use clap::Subcommand;
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use t3rnel_power_testing_core::{ed25519_verify, sha512_hex};

const FORMAT: &str = "t3pt-marketplace-pack-v1";
/// The marketplace's signing key, as published at https://power-testing.t3ratech.co.zw/public/keys.
const MARKETPLACE_KEY: &str = "MCowBQYDK2VwAyEApa3ZlkwPC2qQe9ff/zSRMmovnvVr0MUYG1paWJRV6gQ=";

#[derive(Subcommand)]
pub(crate) enum PackCmd {
    /// Check the signature of a downloaded pack and install it for every project.
    Install {
        file: PathBuf,
        /// PEM file of another marketplace's signing key.
        #[arg(long)]
        public_key: Option<PathBuf>,
    },
    /// List the installed packs.
    List,
    /// Remove an installed pack.
    Remove { name: String },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Download {
    pack: String,
    sha512: String,
    signature_hex: String,
}

#[derive(Deserialize)]
struct Pack {
    format: String,
    slug: String,
    version: String,
    title: String,
    files: Vec<PackFile>,
}

#[derive(Deserialize)]
struct PackFile {
    path: String,
    text: String,
}

pub(crate) fn dispatch(home: &Path, cmd: PackCmd) -> Result<Value> {
    match cmd {
        PackCmd::Install { file, public_key } => {
            let text = std::fs::read_to_string(&file).with_context(|| format!("read {}", file.display()))?;
            let key = match public_key {
                Some(path) => std::fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?,
                None => MARKETPLACE_KEY.to_string(),
            };
            install(home, &text, &key)
        }
        PackCmd::List => list(home),
        PackCmd::Remove { name } => remove(home, &name),
    }
}

fn is_plain_name(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

fn is_plain_path(path: &str) -> bool {
    path.strip_suffix(".md").is_some_and(|stem| stem.split('/').all(is_plain_name))
}

/// The 32 key bytes at the end of an Ed25519 public key in PEM or bare base64.
fn key_bytes(pem: &str) -> Result<[u8; 32]> {
    let body: String = pem.lines().filter(|l| !l.starts_with("-----")).map(str::trim).collect();
    let der = B64.decode(body).context("the public key is not valid PEM")?;
    match der.len() {
        44 => Ok(der[12..].try_into()?),
        n => bail!("an Ed25519 public key has 44 bytes, this one has {n}"),
    }
}

fn verified(text: &str, public_key: &str) -> Result<Pack> {
    let file: Download = serde_json::from_str(text).context("this is not a pack downloaded from the marketplace")?;
    let pack: Pack = serde_json::from_str(&file.pack).context("the pack inside the file cannot be read")?;
    if pack.format != FORMAT {
        bail!("this version of t3pt cannot install the format {}", pack.format);
    }
    let signature: [u8; 64] = hex::decode(&file.signature_hex)
        .ok()
        .and_then(|b| b.try_into().ok())
        .context("the signature cannot be read")?;
    let signed = format!("{FORMAT}\n{}\n{}\n{}", pack.slug, pack.version, file.sha512);
    if sha512_hex(file.pack.as_bytes()) != file.sha512 || !ed25519_verify(&key_bytes(public_key)?, signed.as_bytes(), &signature) {
        bail!("the signature does not match, so nothing was installed. Download the pack again");
    }
    if !is_plain_name(&pack.slug) || pack.files.is_empty() {
        bail!("the pack has no usable name or no files");
    }
    if let Some(f) = pack.files.iter().find(|f| !is_plain_path(&f.path)) {
        bail!("the pack holds a file that is not plain Markdown: {:?}", f.path);
    }
    Ok(pack)
}

fn install(home: &Path, text: &str, public_key: &str) -> Result<Value> {
    let pack = verified(text, public_key)?;
    let root = home.join("knowledge");
    let target = root.join(&pack.slug);
    std::fs::create_dir_all(&root)?;
    // Written beside the old version and swapped in, so an interrupted install leaves the old one working.
    let staged = tempfile::Builder::new().prefix(".installing-").tempdir_in(&root)?;
    // JSON strings are valid YAML, whatever the title holds.
    let manifest = format!("name: {}\nversion: {}\ndescription: {}\n", json!(pack.slug), json!(pack.version), json!(pack.title));
    std::fs::write(staged.path().join("pack.yaml"), manifest)?;
    for f in &pack.files {
        let path = staged.path().join(&f.path);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, &f.text)?;
    }
    if target.exists() {
        std::fs::remove_dir_all(&target).with_context(|| format!("replace {}", target.display()))?;
    }
    std::fs::rename(staged.path(), &target)?;
    Ok(json!({ "installed": pack.slug, "version": pack.version, "files": pack.files.len(), "folder": target }))
}

fn list(home: &Path) -> Result<Value> {
    let mut packs = Vec::new();
    if let Ok(entries) = std::fs::read_dir(home.join("knowledge")) {
        for dir in entries.filter_map(|e| e.ok()).map(|e| e.path()) {
            let name = dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            if let Ok(manifest) = std::fs::read_to_string(dir.join("pack.yaml")) {
                if is_plain_name(&name) {
                    let version = manifest.lines().find_map(|l| l.strip_prefix("version: ")).unwrap_or("").trim_matches('"');
                    packs.push(json!({ "name": name, "version": version }));
                }
            }
        }
    }
    packs.sort_by_key(|p| p["name"].to_string());
    Ok(json!({ "packs": packs }))
}

fn remove(home: &Path, name: &str) -> Result<Value> {
    let dir = home.join("knowledge").join(name);
    if !is_plain_name(name) || !dir.join("pack.yaml").is_file() {
        bail!("no pack named {name} is installed");
    }
    std::fs::remove_dir_all(&dir)?;
    Ok(json!({ "removed": name }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::LazyLock;
    use t3rnel_power_testing_core::{ed25519_sign, generate_ed25519_keypair};

    static KEYS: LazyLock<([u8; 32], [u8; 32])> = LazyLock::new(|| {
        let (secret, public) = generate_ed25519_keypair();
        (*secret, public)
    });

    fn public_key() -> String {
        let mut der = vec![0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00];
        der.extend(KEYS.1);
        format!("-----BEGIN PUBLIC KEY-----\n{}\n-----END PUBLIC KEY-----\n", B64.encode(der))
    }

    fn download(version: &str, path: &str, text: &str) -> String {
        let pack = json!({ "format": FORMAT, "slug": "card-payments", "version": version, "title": "Cards: \"all\" of them",
            "files": [{ "path": path, "text": text }] })
        .to_string();
        let sha512 = sha512_hex(pack.as_bytes());
        let signature = ed25519_sign(&KEYS.0, format!("{FORMAT}\ncard-payments\n{version}\n{sha512}").as_bytes());
        json!({ "pack": pack, "sha512": sha512, "signatureHex": hex::encode(signature) }).to_string()
    }

    #[test]
    fn a_signed_pack_is_installed_replaced_listed_and_removed() {
        let home = tempfile::tempdir().unwrap();
        install(home.path(), &download("1.0.0", "journeys/pay.md", "# Pay"), &public_key()).unwrap();
        install(home.path(), &download("1.1.0", "refund.md", "# Refund"), &public_key()).unwrap();
        let dir = home.path().join("knowledge/card-payments");
        assert_eq!(std::fs::read_to_string(dir.join("refund.md")).unwrap(), "# Refund");
        assert!(!dir.join("journeys").exists(), "files of the old version are gone");
        assert_eq!(list(home.path()).unwrap(), json!({ "packs": [{ "name": "card-payments", "version": "1.1.0" }] }));
        remove(home.path(), "card-payments").unwrap();
        assert!(!dir.exists());
        assert!(remove(home.path(), "../knowledge").is_err());
    }

    #[test]
    fn a_changed_pack_or_another_key_installs_nothing() {
        let home = tempfile::tempdir().unwrap();
        let good = download("1.0.0", "a.md", "# Pay");
        let changed = good.replace("# Pay", "# Lie");
        assert_ne!(good, changed);
        assert!(install(home.path(), &changed, &public_key()).is_err());
        assert!(install(home.path(), &good, MARKETPLACE_KEY).is_err());
        assert!(!home.path().join("knowledge").exists());
    }

    #[test]
    fn a_signed_pack_cannot_write_outside_its_folder() {
        let home = tempfile::tempdir().unwrap();
        for path in ["../../evil.md", "/tmp/evil.md", "a/../b.md", "run.sh", "pack.yaml", ".md"] {
            assert!(install(home.path(), &download("1.0.0", path, "x"), &public_key()).is_err(), "{path}");
        }
        assert!(!home.path().join("knowledge").exists());
    }

    #[test]
    fn the_published_key_can_be_read() {
        key_bytes(MARKETPLACE_KEY).unwrap();
    }
}
