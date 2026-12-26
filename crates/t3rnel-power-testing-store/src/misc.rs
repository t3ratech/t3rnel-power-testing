//! Surfaces, personas, journeys, documents, knowledge, leases, artefacts, and compiled tests.

use crate::{escape_like_pattern, Store};
use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use t3rnel_power_testing_core::*;

// ------------------------------------------------------------- surfaces

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct SurfaceRow {
    pub id: SurfaceId,
    pub project_id: ProjectId,
    pub kind: String,
    pub name: String,
    pub base: Option<String>,
    pub package: Option<String>,
    pub driver: Option<String>,
    pub proxy_of: Option<SurfaceId>,
    pub proxy: bool,
    pub env: String,
    pub created_at: DateTime<Utc>,
}

impl SurfaceRow {
    pub fn to_surface(&self) -> Result<Surface> {
        Ok(Surface {
            id: self.id,
            project_id: self.project_id,
            kind: serde_json::from_value(Value::String(self.kind.clone()))
                .unwrap_or(SurfaceKind::Other(self.kind.clone())),
            name: self.name.clone(),
            base: self.base.clone(),
            package: self.package.clone(),
            driver: self.driver.as_deref().and_then(BrowserDriverKind::parse),
            proxy_of: self.proxy_of,
            proxy: self.proxy,
            env: serde_json::from_value(Value::String(self.env.clone()))
                .unwrap_or(EnvironmentTag::Local),
            created_at: self.created_at,
        })
    }
}

pub async fn upsert_surface(store: &Store, s: &Surface) -> Result<SurfaceId> {
    let kind_val = serde_json::to_value(&s.kind)?;
    let kind_str = kind_val.as_str().unwrap_or(s.kind.as_str()).to_string();
    let driver_str = s.driver.map(|d| d.as_str().to_string());
    let env_str = s.env.as_str().to_string();

    sqlx::query(
        r#"INSERT INTO surfaces (id, project_id, kind, name, base, package, driver,
             proxy_of, proxy, env)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)
           ON CONFLICT (id) DO UPDATE SET name=EXCLUDED.name, base=EXCLUDED.base,
             package=EXCLUDED.package, kind=EXCLUDED.kind, driver=EXCLUDED.driver,
             env=EXCLUDED.env, proxy=EXCLUDED.proxy, updated_at=now()"#,
    )
    .bind(s.id)
    .bind(s.project_id)
    .bind(kind_str)
    .bind(&s.name)
    .bind(&s.base)
    .bind(&s.package)
    .bind(driver_str)
    .bind(s.proxy_of)
    .bind(s.proxy)
    .bind(env_str)
    .execute(store.pool())
    .await?;
    Ok(s.id)
}

pub async fn get_surface(store: &Store, id: SurfaceId) -> Result<Option<Surface>> {
    let row = sqlx::query_as::<_, SurfaceRow>("SELECT * FROM surfaces WHERE id=$1")
        .bind(id)
        .fetch_optional(store.pool())
        .await?;
    row.map(|r| r.to_surface()).transpose()
}

pub async fn surfaces_for_project(store: &Store, project_id: ProjectId) -> Result<Vec<Surface>> {
    let rows = sqlx::query_as::<_, SurfaceRow>(
        "SELECT * FROM surfaces WHERE project_id=$1 ORDER BY created_at",
    )
    .bind(project_id)
    .fetch_all(store.pool())
    .await?;
    rows.iter().map(|r| r.to_surface()).collect()
}

// ------------------------------------------------------------- personas

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct PersonaRow {
    pub id: PersonaId,
    pub project_id: ProjectId,
    pub name: String,
    pub role: Option<String>,
    pub surfaces: Value,
    pub credential_refs: Value,
    pub locale: Option<String>,
    pub theme: Option<String>,
    pub viewport: Option<String>,
    pub notes: Option<String>,
}

impl PersonaRow {
    pub fn to_persona(&self) -> Result<Persona> {
        Ok(Persona {
            id: self.id,
            project_id: self.project_id,
            name: self.name.clone(),
            role: self.role.clone(),
            surfaces: serde_json::from_value(self.surfaces.clone())?,
            credential_refs: serde_json::from_value(self.credential_refs.clone())?,
            locale: self.locale.clone(),
            theme: self.theme.clone(),
            viewport: self.viewport.clone(),
            notes: self.notes.clone(),
        })
    }
}

pub async fn upsert_persona(store: &Store, p: &Persona) -> Result<PersonaId> {
    sqlx::query(
        r#"INSERT INTO personas (id, project_id, name, role, surfaces, credential_refs,
             locale, theme, viewport, notes)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)
           ON CONFLICT (id) DO UPDATE SET name=EXCLUDED.name, role=EXCLUDED.role,
             surfaces=EXCLUDED.surfaces, credential_refs=EXCLUDED.credential_refs,
             notes=EXCLUDED.notes"#,
    )
    .bind(p.id)
    .bind(p.project_id)
    .bind(&p.name)
    .bind(&p.role)
    .bind(serde_json::to_value(&p.surfaces)?)
    .bind(serde_json::to_value(&p.credential_refs)?)
    .bind(&p.locale)
    .bind(&p.theme)
    .bind(&p.viewport)
    .bind(&p.notes)
    .execute(store.pool())
    .await?;
    Ok(p.id)
}

pub async fn personas_for_project(store: &Store, project_id: ProjectId) -> Result<Vec<Persona>> {
    let rows = sqlx::query_as::<_, PersonaRow>(
        "SELECT * FROM personas WHERE project_id=$1 ORDER BY name",
    )
    .bind(project_id)
    .fetch_all(store.pool())
    .await?;
    rows.iter().map(|r| r.to_persona()).collect()
}

// ------------------------------------------------------------- journeys

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct JourneyRow {
    pub id: JourneyId,
    pub project_id: ProjectId,
    pub name: String,
    pub claim_ids: Value,
    pub personas: Value,
    pub steps: Value,
    pub variant: String,
    pub repeat: i32,
    pub cleanup: Value,
    pub intent: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl JourneyRow {
    pub fn to_journey(&self) -> Result<Journey> {
        Ok(Journey {
            id: self.id,
            project_id: self.project_id,
            name: self.name.clone(),
            claim_ids: serde_json::from_value(self.claim_ids.clone())?,
            personas: serde_json::from_value(self.personas.clone())?,
            steps: serde_json::from_value(self.steps.clone())?,
            variant: self.variant.clone(),
            repeat: self.repeat.max(0) as u32,
            cleanup: serde_json::from_value(self.cleanup.clone())?,
            intent: self.intent.clone(),
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

pub async fn upsert_journey(store: &Store, j: &Journey) -> Result<JourneyId> {
    sqlx::query(
        r#"INSERT INTO journeys (id, project_id, name, claim_ids, personas, steps,
             variant, repeat, cleanup, intent)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)
           ON CONFLICT (id) DO UPDATE SET name=EXCLUDED.name, steps=EXCLUDED.steps,
             claim_ids=EXCLUDED.claim_ids, personas=EXCLUDED.personas,
             cleanup=EXCLUDED.cleanup, updated_at=now()"#,
    )
    .bind(j.id)
    .bind(j.project_id)
    .bind(&j.name)
    .bind(serde_json::to_value(&j.claim_ids)?)
    .bind(serde_json::to_value(&j.personas)?)
    .bind(serde_json::to_value(&j.steps)?)
    .bind(&j.variant)
    .bind(j.repeat as i32)
    .bind(serde_json::to_value(&j.cleanup)?)
    .bind(&j.intent)
    .execute(store.pool())
    .await?;
    Ok(j.id)
}

pub async fn get_journey(store: &Store, id: JourneyId) -> Result<Option<Journey>> {
    let row = sqlx::query_as::<_, JourneyRow>("SELECT * FROM journeys WHERE id=$1")
        .bind(id)
        .fetch_optional(store.pool())
        .await?;
    row.map(|r| r.to_journey()).transpose()
}

pub async fn journeys_for_project(store: &Store, project_id: ProjectId) -> Result<Vec<Journey>> {
    let rows = sqlx::query_as::<_, JourneyRow>(
        "SELECT * FROM journeys WHERE project_id=$1 ORDER BY created_at",
    )
    .bind(project_id)
    .fetch_all(store.pool())
    .await?;
    rows.iter().map(|r| r.to_journey()).collect()
}

// ------------------------------------------------------------- documents

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct DocumentRow {
    pub id: DocumentId,
    pub project_id: ProjectId,
    pub title: String,
    pub doc_type: Option<String>,
    pub version: Option<String>,
    pub source_uri: String,
    pub sha512: String,
    pub span_count: i32,
    pub ingested_at: DateTime<Utc>,
    pub superseded_by: Option<DocumentId>,
    /// Whether the Archivist writes claims from it.
    pub extract_claims: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct DocumentSpanRow {
    pub id: i64,
    pub document_id: DocumentId,
    pub span_id: String,
    pub kind: String,
    pub text: String,
    pub section: Option<String>,
    pub ordinal: i32,
}

#[derive(Debug, Clone)]
pub struct NewDocumentSpan {
    pub span_id: String,
    pub kind: String,
    pub text: String,
    pub section: Option<String>,
    pub ordinal: i32,
}

#[allow(clippy::too_many_arguments)]
pub async fn upsert_document(
    store: &Store,
    project_id: ProjectId,
    title: &str,
    doc_type: Option<&str>,
    version: Option<&str>,
    source_uri: &str,
    sha512: &str,
    span_count: usize,
    extract_claims: bool,
) -> Result<DocumentId> {
    let id = DocumentId::new();
    let row: (DocumentId,) = sqlx::query_as(
        r#"INSERT INTO documents (id, project_id, title, doc_type, version, source_uri,
             sha512, span_count, extract_claims)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)
           ON CONFLICT (project_id, sha512) DO UPDATE SET title=EXCLUDED.title,
             version=EXCLUDED.version, span_count=EXCLUDED.span_count,
             extract_claims=EXCLUDED.extract_claims
           RETURNING id"#,
    )
    .bind(id)
    .bind(project_id)
    .bind(title)
    .bind(doc_type)
    .bind(version)
    .bind(source_uri)
    .bind(sha512)
    .bind(span_count as i32)
    .bind(extract_claims)
    .fetch_one(store.pool())
    .await?;
    Ok(row.0)
}

pub async fn insert_document_spans(
    store: &Store,
    document_id: DocumentId,
    spans: &[NewDocumentSpan],
) -> Result<()> {
    let mut tx = store.pool().begin().await?;
    for sp in spans {
        sqlx::query(
            r#"INSERT INTO document_spans (document_id, span_id, kind, text, section, ordinal)
               VALUES ($1,$2,$3,$4,$5,$6)
               ON CONFLICT (document_id, span_id) DO UPDATE SET
                 kind=EXCLUDED.kind, text=EXCLUDED.text, section=EXCLUDED.section, ordinal=EXCLUDED.ordinal"#,
        )
        .bind(document_id)
        .bind(&sp.span_id)
        .bind(&sp.kind)
        .bind(&sp.text)
        .bind(&sp.section)
        .bind(sp.ordinal)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

pub async fn list_documents(store: &Store, project_id: ProjectId) -> Result<Vec<DocumentRow>> {
    Ok(sqlx::query_as::<_, DocumentRow>(
        "SELECT * FROM documents WHERE project_id=$1 ORDER BY ingested_at DESC",
    )
    .bind(project_id)
    .fetch_all(store.pool())
    .await?)
}

pub async fn get_document_spans(
    store: &Store,
    document_id: DocumentId,
) -> Result<Vec<DocumentSpanRow>> {
    Ok(sqlx::query_as::<_, DocumentSpanRow>(
        "SELECT * FROM document_spans WHERE document_id=$1 ORDER BY ordinal",
    )
    .bind(document_id)
    .fetch_all(store.pool())
    .await?)
}

/// Issue logs and runbooks record history and operations; their sentences are not
/// claims about how the system should behave.
pub fn states_behaviour(doc_type: Option<&str>) -> bool {
    !matches!(doc_type, Some("issues" | "runbook"))
}

/// Characters of a document one Archivist task reads: a longer document goes out in parts, never cut.
const PART_CHARS: usize = 12_000;

/// A run of a document's passages, by ordinal, both ends included.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentPart {
    pub document_id: DocumentId,
    pub from: i32,
    pub to: i32,
}

/// The parts of the project's documents that no Archivist finished reading and that are not in
/// `run_id`'s queue. A claim that points to a document does not make it read.
pub async fn unread_document_parts(
    store: &Store,
    project_id: ProjectId,
    run_id: RunId,
) -> Result<Vec<DocumentPart>> {
    let taken: Vec<(String, i32, i32)> = sqlx::query_as(
        r#"SELECT payload->>'document_id', (payload->>'from')::int, (payload->>'to')::int
           FROM a2a_tasks
           WHERE kind='ingest.document' AND payload->>'project_id'=$1
             AND payload ? 'from' AND payload ? 'to'
             AND ((state='completed' AND status_message->>'stopped'='finished')
                  OR (run_id=$2 AND state IN ('submitted','working','input-required','auth-required')))"#,
    )
    .bind(project_id.to_string())
    .bind(run_id)
    .fetch_all(store.pool())
    .await?;
    let mut parts = Vec::new();
    for doc in list_documents(store, project_id).await? {
        if !doc.extract_claims || doc.superseded_by.is_some() || !states_behaviour(doc.doc_type.as_deref()) {
            continue;
        }
        let id = doc.id.to_string();
        let mut part: Option<(DocumentPart, usize)> = None;
        for span in get_document_spans(store, doc.id).await? {
            let read = taken.iter().any(|(d, from, to)| *d == id && (*from..=*to).contains(&span.ordinal));
            let size = span.text.chars().count();
            match &mut part {
                Some((p, chars)) if !read && *chars + size <= PART_CHARS => {
                    p.to = span.ordinal;
                    *chars += size;
                }
                _ => {
                    parts.extend(part.take().map(|(p, _)| p));
                    if !read {
                        part = Some((DocumentPart { document_id: doc.id, from: span.ordinal, to: span.ordinal }, size));
                    }
                }
            }
        }
        parts.extend(part.map(|(p, _)| p));
    }
    Ok(parts)
}

pub async fn supersede(
    store: &Store,
    project_id: ProjectId,
    doc_type: &str,
    keep: DocumentId,
) -> Result<u64> {
    let r = sqlx::query(
        "UPDATE documents SET superseded_by=$3 WHERE project_id=$1 AND doc_type=$2 AND id<>$3 AND superseded_by IS NULL",
    )
    .bind(project_id)
    .bind(doc_type)
    .bind(keep)
    .execute(store.pool())
    .await?;
    Ok(r.rows_affected())
}

// ------------------------------------------------------------- knowledge

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct KnowledgeRow {
    pub id: KnowledgeId,
    pub project_id: ProjectId,
    pub kind: String,
    pub title: String,
    pub body: String,
    pub tags: Value,
    pub source: Option<Value>,
    pub confidence: f32,
    pub status: String,
    pub version: i32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KnowledgeEntry {
    pub project_id: ProjectId,
    pub kind: String,
    pub title: String,
    pub body: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub source: Option<Value>,
    #[serde(default = "default_conf")]
    pub confidence: f32,
    #[serde(default = "default_status")]
    pub status: String,
    #[serde(default = "default_ver")]
    pub version: u32,
}

fn default_conf() -> f32 {
    0.5
}
fn default_status() -> String {
    "active".into()
}
fn default_ver() -> u32 {
    1
}

pub async fn insert_knowledge(store: &Store, k: &KnowledgeEntry) -> Result<KnowledgeId> {
    let id = KnowledgeId::new();
    sqlx::query(
        r#"INSERT INTO knowledge (id, project_id, kind, title, body, tags, source,
             confidence, status, version)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)"#,
    )
    .bind(id)
    .bind(k.project_id)
    .bind(&k.kind)
    .bind(&k.title)
    .bind(&k.body)
    .bind(serde_json::to_value(&k.tags)?)
    .bind(&k.source)
    .bind(k.confidence)
    .bind(&k.status)
    .bind(k.version as i32)
    .execute(store.pool())
    .await?;
    Ok(id)
}

pub async fn search_knowledge(
    store: &Store,
    project_id: ProjectId,
    query: &str,
    limit: i64,
) -> Result<Vec<KnowledgeRow>> {
    let escaped = escape_like_pattern(query);
    Ok(sqlx::query_as::<_, KnowledgeRow>(
        r#"SELECT * FROM knowledge
           WHERE project_id=$1 AND status='active'
             AND (title ILIKE '%'||$2||'%' ESCAPE '\' OR body ILIKE '%'||$2||'%' ESCAPE '\')
           ORDER BY confidence DESC LIMIT $3"#,
    )
    .bind(project_id)
    .bind(&escaped)
    .bind(limit)
    .fetch_all(store.pool())
    .await?)
}

pub async fn all_active(store: &Store, project_id: ProjectId) -> Result<Vec<KnowledgeRow>> {
    Ok(sqlx::query_as::<_, KnowledgeRow>(
        "SELECT * FROM knowledge WHERE project_id=$1 AND status='active' ORDER BY kind, title",
    )
    .bind(project_id)
    .fetch_all(store.pool())
    .await?)
}

// ------------------------------------------------------------- leases

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct LeaseRow {
    pub id: LeaseId,
    pub run_id: RunId,
    pub holder: String,
    pub resource_kind: String,
    pub resource_id: String,
    pub expires_at: DateTime<Utc>,
    pub released_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

pub async fn try_acquire(
    store: &Store,
    run_id: RunId,
    holder: &str,
    resource_kind: &str,
    resource_id: &str,
    ttl_secs: i64,
) -> Result<Option<LeaseRow>> {
    let mut tx = store.pool().begin().await?;
    sqlx::query(
        "UPDATE leases SET released_at=now() WHERE resource_kind=$1 AND resource_id=$2 AND released_at IS NULL AND expires_at<now()",
    )
    .bind(resource_kind)
    .bind(resource_id)
    .execute(&mut *tx)
    .await?;

    let id = LeaseId::new();
    let row = sqlx::query_as::<_, LeaseRow>(
        r#"INSERT INTO leases (id, run_id, holder, resource_kind, resource_id, expires_at)
           SELECT $1,$2,$3,$4,$5, now() + make_interval(secs => $6::double precision)
           WHERE NOT EXISTS (
             SELECT 1 FROM leases WHERE resource_kind=$4 AND resource_id=$5
               AND released_at IS NULL AND expires_at>now())
           RETURNING *"#,
    )
    .bind(id)
    .bind(run_id)
    .bind(holder)
    .bind(resource_kind)
    .bind(resource_id)
    .bind(ttl_secs.max(1) as f64)
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(row)
}

pub async fn release(store: &Store, id: LeaseId) -> Result<()> {
    sqlx::query("UPDATE leases SET released_at=now() WHERE id=$1")
        .bind(id)
        .execute(store.pool())
        .await?;
    Ok(())
}

// ------------------------------------------------------------- artefacts

pub struct ArtefactStore {
    dir: std::path::PathBuf,
}

impl ArtefactStore {
    pub fn new(dir: impl Into<std::path::PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn put(&self, bytes: &[u8], mime: &str) -> Result<ArtefactRef> {
        use sha2::Digest;
        let digest = sha2::Sha512::digest(bytes);
        let sha = hex::encode(digest);
        let sub = &sha[..2];
        let path = self.dir.join(sub).join(&sha);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if !path.exists() {
            std::fs::write(&path, bytes)?;
        }
        let _ = std::fs::write(path.with_extension("mime"), mime);
        Ok(ArtefactRef {
            role: String::new(),
            sha512: sha,
            bytes: bytes.len() as u64,
            mime: mime.to_string(),
            label: None,
        })
    }

    pub fn get(&self, sha512: &str) -> Result<Vec<u8>> {
        if sha512.len() < 4 || !sha512.chars().all(|c| c.is_ascii_hexdigit()) {
            anyhow::bail!("invalid artefact sha512");
        }
        let path = self.dir.join(&sha512[..2]).join(sha512);
        Ok(std::fs::read(path)?)
    }

    pub fn mime_of(&self, sha512: &str) -> String {
        if sha512.len() < 4 || !sha512.chars().all(|c| c.is_ascii_hexdigit()) {
            return "application/octet-stream".into();
        }
        let path = self.dir.join(&sha512[..2]).join(sha512);
        std::fs::read_to_string(path.with_extension("mime"))
            .unwrap_or_else(|_| "application/octet-stream".into())
    }
}

// ------------------------------------------------------------- permanent tests

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct TestRow {
    pub id: TestId,
    pub project_id: ProjectId,
    pub name: String,
    pub emitter: String,
    pub repo_path: String,
    pub rel_path: String,
    pub claim_ids: Value,
    pub journey_id: Option<JourneyId>,
    pub sabotage_passed: bool,
    pub committed_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompiledTest {
    pub project_id: ProjectId,
    pub name: String,
    pub emitter: EmitterKind,
    pub repo_path: String,
    pub rel_path: String,
    #[serde(default)]
    pub claim_ids: Vec<ClaimId>,
    #[serde(default)]
    pub journey_id: Option<JourneyId>,
    #[serde(default)]
    pub sabotage_passed: bool,
}

pub async fn insert_test(store: &Store, t: &CompiledTest) -> Result<TestId> {
    let id = TestId::new();
    sqlx::query(
        r#"INSERT INTO tests (id, project_id, name, emitter, repo_path, rel_path,
             claim_ids, journey_id, sabotage_passed)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)"#,
    )
    .bind(id)
    .bind(t.project_id)
    .bind(&t.name)
    .bind(t.emitter.as_str())
    .bind(&t.repo_path)
    .bind(&t.rel_path)
    .bind(serde_json::to_value(&t.claim_ids)?)
    .bind(t.journey_id)
    .bind(t.sabotage_passed)
    .execute(store.pool())
    .await?;
    Ok(id)
}

pub async fn tests_for_project(store: &Store, project_id: ProjectId) -> Result<Vec<TestRow>> {
    Ok(sqlx::query_as::<_, TestRow>(
        "SELECT * FROM tests WHERE project_id=$1 ORDER BY created_at DESC",
    )
    .bind(project_id)
    .fetch_all(store.pool())
    .await?)
}

pub async fn mark_sabotage(store: &Store, id: TestId, passed: bool) -> Result<()> {
    sqlx::query("UPDATE tests SET sabotage_passed=$2 WHERE id=$1")
        .bind(id)
        .bind(passed)
        .execute(store.pool())
        .await?;
    Ok(())
}
