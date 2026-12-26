//! Encrypted write-only secrets vault repository using XChaCha20-Poly1305 AEAD sealing.

use crate::Store;
use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use t3rnel_power_testing_core::*;
use zeroize::Zeroizing;

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct VaultEntryRow {
    pub id: KeyId,
    pub name: String,
    pub provider: String,
    pub algo: String,
    pub salt_b64: String,
    pub nonce_b64: String,
    pub ciphertext_b64: String,
    pub hint: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Non-sensitive metadata safe for API/UI responses.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VaultMeta {
    pub id: KeyId,
    pub name: String,
    pub provider: String,
    pub algo: String,
    pub hint: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl From<&VaultEntryRow> for VaultMeta {
    fn from(r: &VaultEntryRow) -> Self {
        Self {
            id: r.id,
            name: r.name.clone(),
            provider: r.provider.clone(),
            algo: r.algo.clone(),
            hint: r.hint.clone(),
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

pub async fn upsert_secret(
    store: &Store,
    name: &str,
    provider: &str,
    plaintext: &str,
    master_key: &[u8],
) -> Result<VaultMeta> {
    let parsed = VaultMasterKey::from_bytes(master_key)?;
    upsert_secret_with_key(store, name, provider, plaintext, &parsed).await
}

pub async fn upsert_secret_with_key(
    store: &Store,
    name: &str,
    provider: &str,
    plaintext: &str,
    master_key: &VaultMasterKey,
) -> Result<VaultMeta> {
    let sealed = seal_secret_with_key(name, plaintext, master_key)?;
    let id = KeyId::new();
    let row = sqlx::query_as::<_, VaultEntryRow>(
        r#"INSERT INTO vault_entries
             (id, name, provider, algo, salt_b64, nonce_b64, ciphertext_b64, hint)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8)
           ON CONFLICT (name) DO UPDATE SET
             provider=EXCLUDED.provider,
             algo=EXCLUDED.algo,
             salt_b64=EXCLUDED.salt_b64,
             nonce_b64=EXCLUDED.nonce_b64,
             ciphertext_b64=EXCLUDED.ciphertext_b64,
             hint=EXCLUDED.hint,
             updated_at=now()
           RETURNING *"#,
    )
    .bind(id)
    .bind(name)
    .bind(provider)
    .bind(&sealed.algo)
    .bind(&sealed.salt_b64)
    .bind(&sealed.nonce_b64)
    .bind(&sealed.ciphertext_b64)
    .bind(&sealed.hint)
    .fetch_one(store.pool())
    .await?;
    Ok(VaultMeta::from(&row))
}

pub async fn resolve_secret(
    store: &Store,
    name: &str,
    master_key: &[u8],
) -> Result<Option<Zeroizing<String>>> {
    let parsed = VaultMasterKey::from_bytes(master_key)?;
    resolve_secret_with_key(store, name, &parsed).await
}

pub async fn resolve_secret_with_key(
    store: &Store,
    name: &str,
    master_key: &VaultMasterKey,
) -> Result<Option<Zeroizing<String>>> {
    let entry = sqlx::query_as::<_, VaultEntryRow>("SELECT * FROM vault_entries WHERE name=$1")
        .bind(name)
        .fetch_optional(store.pool())
        .await?;
    let Some(row) = entry else {
        return Ok(None);
    };
    let sealed = SealedSecret {
        algo: row.algo,
        salt_b64: row.salt_b64,
        nonce_b64: row.nonce_b64,
        ciphertext_b64: row.ciphertext_b64,
        hint: row.hint,
    };
    Ok(Some(unseal_secret_with_key(&row.name, &sealed, master_key)?))
}

pub async fn list_meta(store: &Store) -> Result<Vec<VaultMeta>> {
    let rows = sqlx::query_as::<_, VaultEntryRow>("SELECT * FROM vault_entries ORDER BY name")
        .fetch_all(store.pool())
        .await?;
    Ok(rows.iter().map(VaultMeta::from).collect())
}

pub async fn delete_secret(store: &Store, name: &str) -> Result<bool> {
    let r = sqlx::query("DELETE FROM vault_entries WHERE name=$1")
        .bind(name)
        .execute(store.pool())
        .await?;
    Ok(r.rows_affected() > 0)
}
