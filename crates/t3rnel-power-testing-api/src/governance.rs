//! Documents, findings, claims, inbox, agents and knowledge endpoints.

use crate::state::{ApiError, ApiState};
use axum::{
    extract::{Path, Query, State},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::Digest;
use t3rnel_power_testing_agent::role_card;
use t3rnel_power_testing_core::*;
use t3rnel_power_testing_host::ports::InboxQuestion;
use t3rnel_power_testing_knowledge::{
    self as knowledge,
    doc::parse_markdown,
};
use t3rnel_power_testing_scoring as scoring;
use t3rnel_power_testing_store::{self as store};
use utoipa::ToSchema;

// ---------- documents / claims / findings ----------

#[utoipa::path(
    get,
    path = "/api/v1/projects/{pid}/documents",
    tag = "documents",
    params(("pid" = String, Path, description = "Project ID")),
    responses((status = 200, description = "Project documents"))
)]
pub async fn list_documents(
    State(s): State<ApiState>,
    Path(pid): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let pid = ProjectId::parse(&pid).map_err(|_| ApiError::bad("bad project id"))?;
    let docs = store::misc::list_documents(&s.store, pid).await?;
    Ok(Json(json!({ "documents": docs })))
}

#[utoipa::path(
    get,
    path = "/api/v1/documents/{id}/spans",
    tag = "documents",
    params(("id" = String, Path, description = "Document ID")),
    responses((status = 200, description = "Document spans"))
)]
pub async fn list_document_spans(
    State(s): State<ApiState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let did = DocumentId::parse(&id).map_err(|_| ApiError::bad("bad document id"))?;
    let spans = store::misc::get_document_spans(&s.store, did).await?;
    Ok(Json(json!({ "spans": spans })))
}

#[derive(Deserialize, ToSchema)]
pub struct IngestDoc {
    pub title: String,
    #[serde(default)]
    pub doc_type: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default = "default_source")]
    pub source_uri: String,
    pub body: String,
    #[serde(default = "default_true")]
    pub extract_claims: bool,
}

fn default_source() -> String {
    "console".into()
}
fn default_true() -> bool {
    true
}

#[utoipa::path(
    post,
    path = "/api/v1/projects/{pid}/documents",
    tag = "documents",
    params(("pid" = String, Path, description = "Project ID")),
    request_body = IngestDoc,
    responses((status = 200, description = "Document ingested"))
)]
pub async fn ingest_document(
    State(s): State<ApiState>,
    Path(pid): Path<String>,
    Json(b): Json<IngestDoc>,
) -> Result<Json<Value>, ApiError> {
    let pid = ProjectId::parse(&pid).map_err(|_| ApiError::bad("bad project id"))?;
    if b.body.trim().is_empty() {
        return Err(ApiError::bad("document body is required"));
    }
    let parsed = parse_markdown(&b.body);
    let mut span_rows = Vec::new();
    let mut ordinal = 0i32;
    for sec in &parsed.sections {
        if !sec.heading.is_empty() {
            ordinal += 1;
            span_rows.push(store::misc::NewDocumentSpan {
                span_id: sec.span_id.clone(),
                kind: "heading".into(),
                text: sec.heading.clone(),
                section: Some(sec.heading.clone()),
                ordinal,
            });
        }
        for p in &sec.paragraphs {
            ordinal += 1;
            span_rows.push(store::misc::NewDocumentSpan {
                span_id: format!("{}.{}", sec.span_id, p.span_id),
                kind: "paragraph".into(),
                text: p.text.clone(),
                section: if sec.heading.is_empty() {
                    None
                } else {
                    Some(sec.heading.clone())
                },
                ordinal,
            });
        }
    }

    let sha = hex::encode(sha2::Sha512::digest(b.body.as_bytes()));
    let title = if b.title.trim().is_empty() {
        parsed.title.clone()
    } else {
        b.title.trim().to_string()
    };
    let doc_id = store::misc::upsert_document(
        &s.store,
        pid,
        &title,
        b.doc_type.as_deref(),
        b.version.as_deref(),
        &b.source_uri,
        &sha,
        span_rows.len(),
        b.extract_claims,
    )
    .await?;

    store::misc::insert_document_spans(&s.store, doc_id, &span_rows).await?;

    let to_read = b.extract_claims && store::misc::states_behaviour(b.doc_type.as_deref());
    Ok(Json(json!({
        "id": doc_id,
        "sha512": sha,
        "span_count": span_rows.len(),
        // The Archivist writes the claims in the next cycle of a run, so an upload has none yet.
        "extraction": if to_read { "pending" } else { "none" },
        "claims_extracted": 0,
        "claim_candidates": 0,
        "claims_truncated": 0,
    })))
}

#[derive(Deserialize, Default)]
pub struct ListFilter {
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub verdict: Option<String>,
    #[serde(default)]
    pub surface_id: Option<String>,
    #[serde(default)]
    pub surface: Option<String>,
    #[serde(default)]
    pub run_id: Option<String>,
    #[serde(default)]
    pub severity: Option<String>,
}

async fn resolve_opt_surface(
    s: &ApiState,
    pid: ProjectId,
    q: &ListFilter,
) -> Result<Option<SurfaceId>, ApiError> {
    let raw = q.surface_id.as_deref().or(q.surface.as_deref()).unwrap_or("");
    if raw.trim().is_empty() {
        return Ok(None);
    }
    let found = crate::surfaces::resolve_surface_ref(&s.store, pid, raw)
        .await?
        .ok_or_else(|| ApiError::bad(format!("unknown surface filter '{raw}'")))?;
    Ok(Some(found.id))
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{pid}/claims",
    tag = "claims",
    params(
        ("pid" = String, Path, description = "Project ID"),
        ("verdict" = Option<String>, Query, description = "Filter by claim verdict"),
        ("surface_id" = Option<String>, Query, description = "Filter by surface UUID or name")
    ),
    responses((status = 200, description = "Project claims"))
)]
pub async fn list_claims(
    State(s): State<ApiState>,
    Path(pid): Path<String>,
    Query(q): Query<ListFilter>,
) -> Result<Json<Value>, ApiError> {
    let pid = ProjectId::parse(&pid).map_err(|_| ApiError::bad("bad project id"))?;
    let verdict = q.verdict.as_deref().and_then(ClaimVerdict::parse);
    let sid = resolve_opt_surface(&s, pid, &q).await?;
    let rows = store::claims::for_project_filtered(&s.store, pid, verdict, sid).await?;
    let rollup = store::claims::rollup(&s.store, pid).await?;
    Ok(Json(json!({ "claims": rows, "rollup": rollup })))
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{pid}/findings",
    tag = "findings",
    params(
        ("pid" = String, Path, description = "Project ID"),
        ("status" = Option<String>, Query, description = "Filter by finding status"),
        ("surface_id" = Option<String>, Query, description = "Filter by surface UUID or name"),
        ("run_id" = Option<String>, Query, description = "Filter by run UUID"),
        ("severity" = Option<String>, Query, description = "Filter by severity")
    ),
    responses((status = 200, description = "Project findings"))
)]
pub async fn list_findings(
    State(s): State<ApiState>,
    Path(pid): Path<String>,
    Query(q): Query<ListFilter>,
) -> Result<Json<Value>, ApiError> {
    let pid = ProjectId::parse(&pid).map_err(|_| ApiError::bad("bad project id"))?;
    let status = q.status.as_deref().and_then(FindingStatus::parse);
    let sid = resolve_opt_surface(&s, pid, &q).await?;
    let rid = q
        .run_id
        .as_deref()
        .filter(|v| !v.trim().is_empty())
        .map(RunId::parse)
        .transpose()
        .map_err(|_| ApiError::bad("bad run_id"))?;
    let sev = q.severity.as_deref().and_then(Severity::parse);
    let rows = store::findings::for_project_filtered(&s.store, pid, status, sid, rid, sev).await?;
    Ok(Json(json!({ "findings": rows })))
}

#[utoipa::path(
    get,
    path = "/api/v1/findings/{id}",
    tag = "findings",
    params(("id" = String, Path, description = "Finding ID")),
    responses((status = 200, description = "Finding"), (status = 404, description = "Not found"))
)]
pub async fn get_finding(
    State(s): State<ApiState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let fid = FindingId::parse(&id).map_err(|_| ApiError::bad("bad finding id"))?;
    let f = store::findings::get(&s.store, fid)
        .await?
        .ok_or_else(|| ApiError::not_found("finding"))?;
    Ok(Json(json!(f)))
}

#[derive(Deserialize, ToSchema)]
pub struct UpdateFinding {
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub severity: Option<String>,
    /// Why, or what was done; it is added to the finding's history before the change.
    #[serde(default)]
    pub note: Option<String>,
}

/// A bug as it was seen. It has no status: what happens to it later is recorded as steps.
#[derive(Deserialize, ToSchema)]
pub struct ReportFinding {
    pub title: String,
    pub description: String,
    #[serde(default)]
    pub severity: Option<String>,
    #[serde(default)]
    pub repro: Vec<String>,
}

#[utoipa::path(
    post,
    path = "/api/v1/projects/{pid}/findings",
    tag = "findings",
    params(("pid" = String, Path, description = "Project ID")),
    request_body = ReportFinding,
    responses((status = 200, description = "Finding recorded, or the open one it repeats"))
)]
pub async fn report_finding(
    State(s): State<ApiState>,
    Path(pid): Path<String>,
    Json(b): Json<ReportFinding>,
) -> Result<Json<Value>, ApiError> {
    let pid = ProjectId::parse(&pid).map_err(|_| ApiError::bad("bad project id"))?;
    let (title, description) = (b.title.trim(), b.description.trim());
    if title.is_empty() || description.is_empty() {
        return Err(ApiError::bad("say what is wrong in the title and what was seen in the description"));
    }
    let severity = match &b.severity {
        Some(word) => Severity::parse(word).ok_or_else(|| ApiError::bad("bad severity"))?,
        None => Severity::Medium,
    };
    if let Some(open) = store::findings::find_duplicate(&s.store, pid, None, title).await? {
        let reopened = store::findings::record_occurrence(&s.store, open, &b.repro, &[]).await?;
        return Ok(Json(json!({ "id": open, "deduplicated": true, "reopened": reopened })));
    }
    let run = store::runs::list_for_project(&s.store, pid)
        .await?
        .into_iter()
        .max_by_key(|r| r.created_at)
        .ok_or_else(|| ApiError::bad("the project has no run yet; start one first"))?;
    let now = chrono::Utc::now();
    let f = Finding {
        id: FindingId::new(),
        project_id: pid,
        run_id: run.id,
        cycle: None,
        title: title.into(),
        description: description.into(),
        severity,
        status: FindingStatus::Candidate,
        source: "operator".into(),
        surface: None,
        state_fingerprint: None,
        repro: b.repro,
        evidence: vec![],
        judge: None,
        flake: None,
        module: None,
        claim_ids: vec![],
        owner_hint: None,
        created_at: now,
        updated_at: now,
    };
    let id = store::findings::upsert(&s.store, &f).await?;
    Ok(Json(json!({ "id": id, "deduplicated": false })))
}

#[derive(Deserialize, ToSchema)]
pub struct FindingNote {
    pub note: String,
}

#[utoipa::path(
    post,
    path = "/api/v1/findings/{id}/notes",
    tag = "findings",
    params(("id" = String, Path, description = "Finding ID")),
    request_body = FindingNote,
    responses((status = 200, description = "Note added to the finding's history"))
)]
pub async fn note_finding(
    State(s): State<ApiState>,
    Path(id): Path<String>,
    Json(b): Json<FindingNote>,
) -> Result<Json<Value>, ApiError> {
    let fid = FindingId::parse(&id).map_err(|_| ApiError::bad("bad finding id"))?;
    let note = b.note.trim();
    if note.is_empty() {
        return Err(ApiError::bad("the note is empty"));
    }
    store::findings::get(&s.store, fid).await?.ok_or_else(|| ApiError::not_found("finding"))?;
    store::findings::add_note(&s.store, fid, note).await?;
    Ok(Json(json!({ "ok": true, "id": fid })))
}

#[utoipa::path(
    patch,
    path = "/api/v1/findings/{id}",
    tag = "findings",
    params(("id" = String, Path, description = "Finding ID")),
    request_body = UpdateFinding,
    responses((status = 200, description = "Finding updated"))
)]
pub async fn update_finding(
    State(s): State<ApiState>,
    Path(id): Path<String>,
    Json(b): Json<UpdateFinding>,
) -> Result<Json<Value>, ApiError> {
    let fid = FindingId::parse(&id).map_err(|_| ApiError::bad("bad finding id"))?;
    let mut f = store::findings::get(&s.store, fid)
        .await?
        .ok_or_else(|| ApiError::not_found("finding"))?;
    if let Some(st) = b.status {
        f.status = FindingStatus::parse(&st).ok_or_else(|| ApiError::bad("bad status"))?;
    }
    if let Some(sev) = b.severity {
        f.severity = Severity::parse(&sev).ok_or_else(|| ApiError::bad("bad severity"))?;
    }
    f.updated_at = chrono::Utc::now();
    if let Some(note) = b.note.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
        store::findings::add_note(&s.store, fid, note).await?;
    }
    store::findings::upsert(&s.store, &f).await?;
    Ok(Json(json!(f)))
}

#[derive(Deserialize, ToSchema)]
pub struct WaiveFindingBody {
    pub reason: String,
    #[serde(default = "default_waived_by")]
    pub waived_by: String,
}

fn default_waived_by() -> String {
    "operator".into()
}

#[utoipa::path(
    post,
    path = "/api/v1/findings/{id}/waive",
    tag = "findings",
    params(("id" = String, Path, description = "Finding ID")),
    request_body = WaiveFindingBody,
    responses((status = 200, description = "Finding waived"))
)]
pub async fn waive_finding(
    State(s): State<ApiState>,
    Path(id): Path<String>,
    Json(b): Json<WaiveFindingBody>,
) -> Result<Json<Value>, ApiError> {
    let fid = FindingId::parse(&id).map_err(|_| ApiError::bad("bad finding id"))?;
    let updated = scoring::apply_waiver(&s.store, fid, &b.reason, &b.waived_by)
        .await
        .map_err(|e| ApiError::bad(e.to_string()))?;
    Ok(Json(json!({ "ok": true, "finding": updated })))
}

#[utoipa::path(
    get,
    path = "/api/v1/claims/{id}",
    tag = "claims",
    params(("id" = String, Path, description = "Claim ID")),
    responses((status = 200, description = "Claim"), (status = 404, description = "Not found"))
)]
pub async fn get_claim(
    State(s): State<ApiState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let cid = ClaimId::parse(&id).map_err(|_| ApiError::bad("bad claim id"))?;
    let c = store::claims::get(&s.store, cid)
        .await?
        .ok_or_else(|| ApiError::not_found("claim"))?;
    Ok(Json(json!(c)))
}

#[derive(Deserialize, ToSchema)]
pub struct UpdateClaim {
    pub verdict: String,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub covered_by: Vec<String>,
}

#[utoipa::path(
    patch,
    path = "/api/v1/claims/{id}",
    tag = "claims",
    params(("id" = String, Path, description = "Claim ID")),
    request_body = UpdateClaim,
    responses((status = 200, description = "Claim verdict updated"))
)]
pub async fn update_claim(
    State(s): State<ApiState>,
    Path(id): Path<String>,
    Json(b): Json<UpdateClaim>,
) -> Result<Json<Value>, ApiError> {
    let cid = ClaimId::parse(&id).map_err(|_| ApiError::bad("bad claim id"))?;
    let verdict = ClaimVerdict::parse(&b.verdict).ok_or_else(|| ApiError::bad("bad verdict"))?;
    store::claims::set_verdict(&s.store, cid, verdict, b.reason.as_deref(), &b.covered_by).await?;
    let updated = store::claims::get(&s.store, cid).await?;
    Ok(Json(json!({ "ok": true, "claim": updated })))
}

// ---------- inbox & agents ----------

#[derive(Deserialize)]
pub struct InboxQuery {
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
}

#[derive(Deserialize, ToSchema)]
pub struct AskBody {
    pub project_id: String,
    #[serde(default)]
    pub run_id: Option<String>,
    pub question: String,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub blocking: bool,
    #[serde(default)]
    pub context_refs: Vec<String>,
}

#[derive(Deserialize, ToSchema)]
pub struct AnswerBody {
    pub answer: String,
}

#[utoipa::path(
    get,
    path = "/api/v1/inbox",
    tag = "inbox",
    responses((status = 200, description = "Inbox items"))
)]
pub async fn list_inbox(
    State(s): State<ApiState>,
    Query(q): Query<InboxQuery>,
) -> Result<Json<Value>, ApiError> {
    let pid = q
        .project_id
        .as_deref()
        .filter(|v| !v.is_empty())
        .map(ProjectId::parse)
        .transpose()
        .map_err(|_| ApiError::bad("bad project_id"))?;
    let status = q.status.as_deref().filter(|v| !v.is_empty());
    let items = store::inbox::list(&s.store, pid, status).await?;
    Ok(Json(json!({ "items": items })))
}

#[utoipa::path(
    post,
    path = "/api/v1/inbox",
    tag = "inbox",
    request_body = AskBody,
    responses((status = 200, description = "Inbox item created"))
)]
pub async fn ask_inbox(
    State(s): State<ApiState>,
    Json(b): Json<AskBody>,
) -> Result<Json<Value>, ApiError> {
    let pid = ProjectId::parse(&b.project_id).map_err(|_| ApiError::bad("bad project id"))?;
    let rid = b
        .run_id
        .as_deref()
        .filter(|v| !v.is_empty())
        .map(RunId::parse)
        .transpose()
        .map_err(|_| ApiError::bad("bad run id"))?;
    let q = InboxQuestion {
        id: InboxId::new(),
        project_id: pid,
        run_id: rid,
        question: b.question,
        options: b.options,
        blocking: b.blocking,
        context_refs: b.context_refs,
        asked_at: chrono::Utc::now(),
    };
    let host_id = s.host.ask(q.clone()).await.ok();
    let id = match host_id {
        Some(id) if store::inbox::get(&s.store, id).await?.is_some() => id,
        _ => {
            store::inbox::insert(
                &s.store,
                &store::inbox::NewInboxItem {
                    project_id: pid,
                    run_id: rid,
                    kind: "question".into(),
                    question: q.question,
                    options: q.options,
                    blocking: q.blocking,
                    context_refs: q.context_refs,
                },
            )
            .await?
            .id
        }
    };
    Ok(Json(json!({ "id": id })))
}

#[utoipa::path(
    post,
    path = "/api/v1/inbox/{id}/answer",
    tag = "inbox",
    params(("id" = String, Path, description = "Inbox ID")),
    request_body = AnswerBody,
    responses((status = 200, description = "Inbox answered"))
)]
pub async fn answer_inbox(
    State(s): State<ApiState>,
    Path(id): Path<String>,
    Json(b): Json<AnswerBody>,
) -> Result<Json<Value>, ApiError> {
    let iid = InboxId::parse(&id).map_err(|_| ApiError::bad("bad inbox id"))?;
    let row = store::inbox::answer(&s.store, iid, &b.answer)
        .await?
        .ok_or_else(|| ApiError::not_found("inbox item"))?;
    Ok(Json(json!({ "ok": true, "item": row })))
}

#[utoipa::path(
    get,
    path = "/api/v1/agents",
    tag = "agents",
    responses((status = 200, description = "Agent roles and live registrations"))
)]
pub async fn list_agents(State(s): State<ApiState>) -> Result<Json<Value>, ApiError> {
    let roles: Vec<Value> = AgentRole::all()
        .iter()
        .map(|r| {
            let card = role_card(*r);
            json!({
                "role": r.as_str(),
                "title": card.title,
                "summary": card.summary,
                "model_tier": format!("{:?}", r.model_tier()).to_lowercase(),
                "task_kinds": card.task_kinds.iter().map(|k| k.as_str()).collect::<Vec<_>>(),
                "tools": card.tools,
            })
        })
        .collect();
    let registered = store::agents::list(&s.store).await?;
    Ok(Json(json!({ "roles": roles, "registered": registered })))
}

// ---------- knowledge & prompts ----------

#[derive(Deserialize)]
pub struct KnowledgeListQuery {
    pub project_id: String,
}

#[derive(Deserialize)]
pub struct KnowledgeQuery {
    pub q: String,
    pub project_id: String,
    #[serde(default = "default_klimit")]
    pub limit: i64,
}

fn default_klimit() -> i64 {
    20
}

#[derive(Deserialize, ToSchema)]
pub struct PromoteKnowledgeBody {
    pub project_id: String,
    pub title: String,
    pub body: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub diff: Option<String>,
    #[serde(default)]
    pub write_to_pack: bool,
}

#[utoipa::path(
    get,
    path = "/api/v1/knowledge",
    tag = "knowledge",
    responses((status = 200, description = "Knowledge entries"))
)]
pub async fn list_knowledge(
    State(s): State<ApiState>,
    Query(q): Query<KnowledgeListQuery>,
) -> Result<Json<Value>, ApiError> {
    let pid = ProjectId::parse(&q.project_id).map_err(|_| ApiError::bad("bad project id"))?;
    let entries = store::misc::all_active(&s.store, pid).await?;
    Ok(Json(json!({ "entries": entries })))
}

#[utoipa::path(
    get,
    path = "/api/v1/knowledge/search",
    tag = "knowledge",
    responses((status = 200, description = "Knowledge search"))
)]
pub async fn search_knowledge(
    State(s): State<ApiState>,
    Query(q): Query<KnowledgeQuery>,
) -> Result<Json<Value>, ApiError> {
    let pid = ProjectId::parse(&q.project_id).map_err(|_| ApiError::bad("bad project id"))?;
    let limit = q.limit.clamp(1, 200);
    let hits = if q.q.trim().is_empty() {
        store::misc::all_active(&s.store, pid).await?
    } else {
        store::misc::search_knowledge(&s.store, pid, &q.q, limit).await?
    };
    Ok(Json(json!({ "hits": hits })))
}

#[utoipa::path(
    post,
    path = "/api/v1/knowledge/promote",
    tag = "knowledge",
    request_body = PromoteKnowledgeBody,
    responses((status = 200, description = "Promote lesson to project knowledge"))
)]
pub async fn promote_knowledge(
    State(s): State<ApiState>,
    Json(b): Json<PromoteKnowledgeBody>,
) -> Result<Json<Value>, ApiError> {
    let pid = ProjectId::parse(&b.project_id).map_err(|_| ApiError::bad("bad project id"))?;
    if b.title.trim().is_empty() {
        return Err(ApiError::bad("lesson title is required"));
    }
    let pack_dir = if b.write_to_pack {
        Some(s.config.read().await.knowledge_pack.clone())
    } else {
        None
    };

    let decision = knowledge::promote_lesson(
        pack_dir.as_deref(),
        b.title.trim(),
        b.body.trim(),
        &b.tags,
        b.diff.as_deref(),
    )?;

    let mut inserted_id = None;
    if decision.allowed {
        let entry = store::misc::KnowledgeEntry {
            project_id: pid,
            kind: "lesson".into(),
            title: b.title.trim().to_string(),
            body: b.body.trim().to_string(),
            tags: b.tags,
            source: Some(json!({ "promoted_via": "api", "written_path": decision.written_path })),
            confidence: 0.9,
            status: "active".into(),
            version: 1,
        };
        inserted_id = Some(store::misc::insert_knowledge(&s.store, &entry).await?);
    }

    Ok(Json(json!({ "decision": decision, "id": inserted_id })))
}
