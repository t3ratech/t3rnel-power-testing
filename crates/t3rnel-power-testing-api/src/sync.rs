//! Encrypted sync: a project's findings and lessons, sealed on this machine with the vault master key and kept
//! in the owner's T3rnel Power Testing account. The cloud project ID identifies the project on every machine;
//! the cloud sees item names, stack tags and ciphertext, never content.

use crate::state::{ApiError, ApiState};
use axum::{
    extract::{Query, State},
    http::StatusCode,
    Json,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::time::Duration;
use t3rnel_power_testing_core::{
    seal_secret_with_key, unseal_secret_with_key, Finding, FindingStatus, ProjectId, SealedSecret, Severity,
    VaultMasterKey,
};
use t3rnel_power_testing_knowledge::ratchet::validate_never_weaken;
use t3rnel_power_testing_knowledge::sync::{strip_for_pool, validate_pool_contribution, PoolContribution};
use t3rnel_power_testing_store::{self as store, misc::KnowledgeEntry};
use utoipa::ToSchema;
use zeroize::Zeroizing;

/// Vault entry holding the API token made in the customer portal; `T3PT_CLOUD_TOKEN` comes first.
pub const CLOUD_TOKEN_ENTRY: &str = "t3rnel.cloud_token";

#[derive(Deserialize, Default)]
pub struct SyncStatusQuery {
    #[serde(default)]
    pub project_id: Option<String>,
}

#[derive(Deserialize, ToSchema)]
pub struct SyncPushBody {
    pub project_id: String,
    /// The project's ID in the customer portal; remembered once given.
    #[serde(default)]
    pub cloud_project_id: Option<String>,
    #[serde(default)]
    pub stack_tag: Option<String>,
}

#[derive(Deserialize, ToSchema)]
pub struct SyncPullBody {
    pub project_id: String,
    /// The project's ID in the customer portal; remembered once given.
    #[serde(default)]
    pub cloud_project_id: Option<String>,
    #[serde(default)]
    pub stack_tag: Option<String>,
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Deserialize, ToSchema)]
pub struct SyncDeleteBody {
    pub project_id: String,
    /// `{"kind":"project"}`, `{"kind":"item","id":…}`, `{"kind":"stack","stack_tag":…}` or
    /// `{"kind":"date_range","from":…,"to":…}`.
    pub filter: Value,
}

/// What to delete from the cloud copy of one project.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum DeleteFilter {
    Item { id: String },
    Project,
    Stack { stack_tag: String },
    DateRange { from: DateTime<Utc>, to: DateTime<Utc> },
}

impl DeleteFilter {
    fn scope(&self, project: &str) -> Value {
        match self {
            Self::Item { id } => json!({ "mode": "item", "projectId": project, "itemKey": id }),
            Self::Project => json!({ "mode": "project", "projectId": project }),
            Self::Stack { stack_tag } => json!({ "mode": "stack", "projectId": project, "stack": stack_tag }),
            Self::DateRange { from, to } => {
                json!({ "mode": "date_range", "projectId": project, "fromSec": from.timestamp(), "toSec": to.timestamp() })
            }
        }
    }
}

/// One project's items in the owner's account.
struct Cloud {
    base: String,
    token: Zeroizing<String>,
    project: String,
    http: reqwest::Client,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CloudItem {
    item_key: String,
    stack: String,
    #[serde(default)]
    ciphertext_envelope: Option<String>,
}

#[derive(Deserialize)]
struct CloudPage {
    items: Vec<CloudItem>,
    next: Option<String>,
}

/// The parts of a sealed item that leave this machine; the hint, made from the content, does not.
#[derive(Serialize, Deserialize)]
struct Envelope {
    algo: String,
    salt: String,
    nonce: String,
    ciphertext: String,
}

impl Cloud {
    fn new(base: &str, token: Zeroizing<String>, project: String) -> Result<Self, ApiError> {
        let url = reqwest::Url::parse(base).map_err(|_| ApiError::unprocessable("T3PT_SYNC_URL is not a web address"))?;
        let local = matches!(url.host_str(), Some("127.0.0.1" | "[::1]" | "localhost"));
        if url.scheme() != "https" && !(url.scheme() == "http" && local) {
            return Err(ApiError::unprocessable("T3PT_SYNC_URL must start with https://: the cloud token goes there"));
        }
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(20))
            .build()
            .map_err(|e| ApiError::from(anyhow::anyhow!("build sync http client: {e}")))?;
        Ok(Self { base: base.trim_end_matches('/').to_string(), token, project, http })
    }

    async fn call<T: for<'de> Deserialize<'de>>(&self, request: reqwest::RequestBuilder) -> Result<T, ApiError> {
        let gateway = |e: reqwest::Error| {
            ApiError(anyhow::anyhow!("the T3rnel cloud did not answer: {}", e.without_url()), StatusCode::BAD_GATEWAY)
        };
        let resp = request.bearer_auth(self.token.as_str()).send().await.map_err(gateway)?;
        let status = resp.status();
        if status.is_success() {
            return resp.json().await.map_err(gateway);
        }
        let body: Value = resp.json().await.unwrap_or_default();
        let said = body.pointer("/error/message").and_then(Value::as_str).unwrap_or("no reason given");
        // Its 401 is about the cloud token, not about whoever is calling this engine.
        let code = match status {
            StatusCode::FORBIDDEN | StatusCode::NOT_FOUND | StatusCode::PAYLOAD_TOO_LARGE => status,
            s if s.is_client_error() => StatusCode::UNPROCESSABLE_ENTITY,
            _ => StatusCode::BAD_GATEWAY,
        };
        Err(ApiError(anyhow::anyhow!("the T3rnel cloud answered {}: {said}", status.as_u16()), code))
    }

    fn url(&self) -> String {
        format!("{}/v1/sync/blobs", self.base)
    }

    async fn items(&self, stack: Option<&str>, content: bool) -> Result<Vec<CloudItem>, ApiError> {
        let mut found = Vec::new();
        let mut after: Option<String> = None;
        loop {
            let mut query = vec![("projectId", self.project.as_str())];
            if content {
                query.push(("content", "1"));
            }
            query.extend(stack.map(|s| ("stack", s)));
            query.extend(after.as_deref().map(|a| ("after", a)));
            let page: CloudPage = self.call(self.http.get(self.url()).query(&query)).await?;
            found.extend(page.items);
            match page.next {
                Some(next) => after = Some(next),
                None => return Ok(found),
            }
        }
    }

    fn aad(&self, item: &str) -> String {
        format!("sync:{}:{item}", self.project)
    }

    async fn put(&self, item: &str, stack: &str, contrib: &PoolContribution, mk: &VaultMasterKey) -> Result<(), ApiError> {
        let sealed = seal_secret_with_key(&self.aad(item), &serde_json::to_string(contrib)?, mk)?;
        let envelope = Envelope { algo: sealed.algo, salt: sealed.salt_b64, nonce: sealed.nonce_b64, ciphertext: sealed.ciphertext_b64 };
        let body = json!({
            "projectId": self.project,
            "stack": stack,
            "itemKey": item,
            "ciphertextEnvelope": serde_json::to_string(&envelope)?,
        });
        self.call::<Value>(self.http.post(self.url()).json(&body)).await.map(|_| ())
    }

    /// The item as it was sealed, or nothing when another master key sealed it.
    fn open(&self, item: &CloudItem, mk: &VaultMasterKey) -> Option<PoolContribution> {
        let e: Envelope = serde_json::from_str(item.ciphertext_envelope.as_deref()?).ok()?;
        let sealed = SealedSecret { algo: e.algo, salt_b64: e.salt, nonce_b64: e.nonce, ciphertext_b64: e.ciphertext, hint: String::new() };
        let plain = unseal_secret_with_key(&self.aad(&item.item_key), &sealed, mk).ok()?;
        serde_json::from_str(plain.as_str()).ok()
    }

    async fn delete(&self, filter: &DeleteFilter) -> Result<u64, ApiError> {
        let gone: Value = self.call(self.http.delete(self.url()).json(&filter.scope(&self.project))).await?;
        Ok(gone["deletedCount"].as_u64().unwrap_or(0))
    }
}

async fn cloud_token(s: &ApiState, mk: Option<&VaultMasterKey>) -> Result<Option<Zeroizing<String>>, ApiError> {
    if let Some(token) = std::env::var("T3PT_CLOUD_TOKEN").ok().filter(|t| !t.trim().is_empty()) {
        return Ok(Some(Zeroizing::new(token.trim().to_string())));
    }
    match mk {
        Some(mk) => Ok(store::vault::resolve_secret_with_key(&s.store, CLOUD_TOKEN_ENTRY, mk).await?),
        None => Ok(None),
    }
}

/// The cloud copy of a project, remembering its cloud ID when one is given.
async fn connect(s: &ApiState, pid: ProjectId, cloud_project: Option<&str>, mk: &VaultMasterKey) -> Result<Cloud, ApiError> {
    let project = store::projects::get(&s.store, pid).await?.ok_or_else(|| ApiError::not_found("project"))?;
    let mut config = project.config()?;
    let given = cloud_project.map(str::trim).filter(|v| !v.is_empty()).map(String::from);
    let linked = given.clone().or_else(|| config.cloud_project_id.clone()).ok_or_else(|| {
        ApiError::unprocessable("This project is not linked yet. Give cloud_project_id, the ID shown under Projects in the customer portal.")
    })?;
    let token = cloud_token(s, Some(mk)).await?.ok_or_else(|| {
        ApiError::unprocessable(format!(
            "No cloud token. Make an API token in the customer portal and store it in the vault as {CLOUD_TOKEN_ENTRY}, or set T3PT_CLOUD_TOKEN."
        ))
    })?;
    if given.is_some() && given != config.cloud_project_id {
        config.cloud_project_id = given;
        store::projects::update_config(&s.store, pid, &config).await?;
    }
    Cloud::new(&s.config.read().await.sync_url, token, linked)
}

fn contribution_from_finding(f: &Finding, stack_tag: &str) -> PoolContribution {
    let clean_title = strip_for_pool(&f.title);
    let hint_src = if f.description.trim().is_empty() {
        format!("Verify and remediate {} finding on target surface", f.severity.as_str())
    } else {
        f.description.clone()
    };
    let mut clean_hint = strip_for_pool(&hint_src);
    if clean_hint.len() < 16 {
        clean_hint = format!("{clean_hint} (verified defect pattern)").trim().to_string();
    }
    let class = f
        .module
        .as_deref()
        .map(strip_for_pool)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| strip_for_pool(&f.source));
    PoolContribution {
        schema_version: 1,
        stack_tags: vec![stack_tag.to_string()],
        framework: None,
        finding_class: if class.is_empty() {
            "general-defect".into()
        } else {
            class
        },
        severity: f.severity,
        pattern_title: clean_title,
        remediation_hint: clean_hint,
        confidence: f.judge.as_ref().map(|j| j.confidence).unwrap_or(0.8),
    }
}

fn contribution_from_knowledge(
    k: &store::misc::KnowledgeRow,
    stack_tag: &str,
) -> PoolContribution {
    let clean_title = strip_for_pool(&k.title);
    let clean_body = strip_for_pool(&k.body);
    let mut tags = vec![stack_tag.to_string()];
    if let Some(arr) = k.tags.as_array() {
        for v in arr.iter().filter_map(Value::as_str) {
            let clean_tag = strip_for_pool(v);
            if !clean_tag.is_empty() && !tags.contains(&clean_tag) {
                tags.push(clean_tag);
            }
        }
    }
    PoolContribution {
        schema_version: 1,
        stack_tags: tags,
        framework: None,
        finding_class: strip_for_pool(&k.kind),
        severity: Severity::Medium,
        pattern_title: clean_title,
        remediation_hint: clean_body,
        confidence: k.confidence,
    }
}

/// What an item must pass on the way out and on the way in.
fn acceptable(c: &PoolContribution) -> bool {
    validate_pool_contribution(c).is_ok() && validate_never_weaken(&c.pattern_title, &c.remediation_hint, None).allowed
}

#[utoipa::path(
    get,
    path = "/api/v1/sync/status",
    tag = "sync",
    params(("project_id" = Option<String>, Query, description = "Optional project UUID")),
    responses((status = 200, description = "Whether this engine and project are connected to the cloud, and how much is stored there"))
)]
pub async fn sync_status(
    State(s): State<ApiState>,
    Query(q): Query<SyncStatusQuery>,
) -> Result<Json<Value>, ApiError> {
    let cfg = s.config.read().await.clone();
    let mk = cfg.resolve_vault_master_key().ok();
    let mut out = json!({
        "cloud_url": cfg.sync_url,
        "vault_master_key": mk.is_some(),
        "cloud_token": false,
        "cloud_project_id": null,
        "cloud_items": null,
        "cloud_error": null,
        "project_findings": 0,
        "project_knowledge": 0,
    });
    let Some(raw) = q.project_id.as_deref().filter(|v| !v.trim().is_empty()) else {
        out["cloud_token"] = json!(std::env::var("T3PT_CLOUD_TOKEN").is_ok_and(|t| !t.trim().is_empty()));
        return Ok(Json(out));
    };
    let pid = ProjectId::parse(raw).map_err(|_| ApiError::bad("bad project id"))?;
    let project = store::projects::get(&s.store, pid).await?.ok_or_else(|| ApiError::not_found("project"))?;
    out["project_findings"] = json!(store::findings::for_project(&s.store, pid, None).await?.len());
    out["project_knowledge"] = json!(store::misc::all_active(&s.store, pid).await?.len());
    let linked = project.config()?.cloud_project_id;
    out["cloud_project_id"] = json!(linked);
    let token = cloud_token(&s, mk.as_ref()).await?;
    out["cloud_token"] = json!(token.is_some());
    if let (Some(linked), Some(token)) = (linked, token) {
        match Cloud::new(&cfg.sync_url, token, linked)?.items(None, false).await {
            Ok(items) => out["cloud_items"] = json!(items.len()),
            Err(e) => out["cloud_error"] = json!(e.0.to_string()),
        }
    }
    Ok(Json(out))
}

#[utoipa::path(
    post,
    path = "/api/v1/sync/push",
    tag = "sync",
    request_body = SyncPushBody,
    responses((status = 200, description = "New and changed findings and lessons sealed here and stored in the cloud"), (status = 403, description = "The plan does not include encrypted sync"), (status = 422, description = "No vault master key, cloud token or linked project"), (status = 502, description = "The cloud did not answer"))
)]
pub async fn sync_push(
    State(s): State<ApiState>,
    Json(b): Json<SyncPushBody>,
) -> Result<Json<Value>, ApiError> {
    let pid = ProjectId::parse(&b.project_id).map_err(|_| ApiError::bad("bad project id"))?;
    let cfg = s.config.read().await.clone();
    let mk = cfg.resolve_vault_master_key()?;
    let cloud = connect(&s, pid, b.cloud_project_id.as_deref(), &mk).await?;
    let stack = b.stack_tag.as_deref().map(str::trim).filter(|v| !v.is_empty()).unwrap_or(&cfg.project_tag);

    let mut local: Vec<(String, PoolContribution)> = store::findings::for_project(&s.store, pid, None)
        .await?
        .iter()
        .filter(|f| matches!(f.status, FindingStatus::Candidate | FindingStatus::Confirmed))
        .map(|f| (format!("finding-{}", f.id), contribution_from_finding(f, stack)))
        .collect();
    local.extend(
        store::misc::all_active(&s.store, pid)
            .await?
            .iter()
            // What was pulled is in the cloud already, under the name it had where it was made.
            .filter(|k| k.source.as_ref().and_then(|v| v.get("sync_id")).is_none())
            .map(|k| (format!("knowledge-{}", k.id), contribution_from_knowledge(k, stack))),
    );

    let stored: HashMap<String, PoolContribution> = cloud
        .items(None, true)
        .await?
        .into_iter()
        .filter_map(|item| cloud.open(&item, &mk).map(|c| (item.item_key, c)))
        .collect();
    let (mut pushed, mut unchanged, mut skipped_invalid) = (0usize, 0usize, 0usize);
    for (item, contrib) in &local {
        if !acceptable(contrib) {
            skipped_invalid += 1;
        } else if stored.get(item) == Some(contrib) {
            unchanged += 1;
        } else {
            cloud.put(item, stack, contrib, &mk).await?;
            pushed += 1;
        }
    }
    Ok(Json(json!({
        "ok": true,
        "project_id": pid,
        "cloud_project_id": cloud.project,
        "stack_tag": stack,
        "pushed": pushed,
        "unchanged": unchanged,
        "skipped_invalid": skipped_invalid,
    })))
}

#[utoipa::path(
    post,
    path = "/api/v1/sync/pull",
    tag = "sync",
    request_body = SyncPullBody,
    responses((status = 200, description = "Cloud items opened here and added to the project's lessons"), (status = 422, description = "No vault master key, cloud token or linked project"), (status = 502, description = "The cloud did not answer"))
)]
pub async fn sync_pull(
    State(s): State<ApiState>,
    Json(b): Json<SyncPullBody>,
) -> Result<Json<Value>, ApiError> {
    let pid = ProjectId::parse(&b.project_id).map_err(|_| ApiError::bad("bad project id"))?;
    let mk = s.config.read().await.resolve_vault_master_key()?;
    let cloud = connect(&s, pid, b.cloud_project_id.as_deref(), &mk).await?;
    let limit = b.limit.unwrap_or(1000).clamp(1, 5000);

    // A finding of this very project is not news to it.
    let own: HashSet<String> = store::findings::for_project(&s.store, pid, None)
        .await?
        .iter()
        .map(|f| format!("finding-{}", f.id))
        .collect();
    let mut known: HashSet<String> =
        store::misc::all_active(&s.store, pid).await?.into_iter().map(|k| k.title.to_ascii_lowercase()).collect();

    let (mut imported, mut skipped_duplicate, mut skipped_invalid, mut unreadable) = (0usize, 0usize, 0usize, 0usize);
    let mut titles = Vec::new();
    let stack = b.stack_tag.as_deref().map(str::trim).filter(|v| !v.is_empty());
    for item in cloud.items(stack, true).await? {
        if imported == limit {
            break;
        }
        let Some(contrib) = cloud.open(&item, &mk) else {
            unreadable += 1;
            continue;
        };
        if own.contains(&item.item_key) || known.contains(&contrib.pattern_title.to_ascii_lowercase()) {
            skipped_duplicate += 1;
            continue;
        }
        if !acceptable(&contrib) {
            skipped_invalid += 1;
            continue;
        }
        known.insert(contrib.pattern_title.to_ascii_lowercase());
        store::misc::insert_knowledge(
            &s.store,
            &KnowledgeEntry {
                project_id: pid,
                kind: "lesson".into(),
                title: contrib.pattern_title.clone(),
                body: contrib.remediation_hint.clone(),
                tags: contrib.stack_tags.clone(),
                source: Some(json!({ "sync_id": item.item_key, "stack": item.stack, "finding_class": contrib.finding_class })),
                confidence: contrib.confidence.clamp(0.1, 1.0),
                status: "active".into(),
                version: 1,
            },
        )
        .await?;
        titles.push(contrib.pattern_title);
        imported += 1;
    }
    Ok(Json(json!({
        "ok": true,
        "project_id": pid,
        "cloud_project_id": cloud.project,
        "imported": imported,
        "skipped_duplicate": skipped_duplicate,
        "skipped_invalid": skipped_invalid,
        // Sealed with another vault master key: use the same key on every machine.
        "unreadable": unreadable,
        "titles": titles,
    })))
}

#[utoipa::path(
    post,
    path = "/api/v1/sync/delete",
    tag = "sync",
    request_body = SyncDeleteBody,
    responses((status = 200, description = "Items of this project deleted from the cloud"), (status = 400, description = "Unclear what to delete"), (status = 422, description = "No vault master key, cloud token or linked project"))
)]
pub async fn sync_delete(
    State(s): State<ApiState>,
    Json(b): Json<SyncDeleteBody>,
) -> Result<Json<Value>, ApiError> {
    let filter: DeleteFilter =
        serde_json::from_value(b.filter).map_err(|e| ApiError::bad(format!("invalid sync delete filter: {e}")))?;
    let pid = ProjectId::parse(&b.project_id).map_err(|_| ApiError::bad("bad project id"))?;
    let mk = s.config.read().await.resolve_vault_master_key()?;
    let cloud = connect(&s, pid, None, &mk).await?;
    let deleted = cloud.delete(&filter).await?;
    Ok(Json(json!({ "ok": true, "cloud_project_id": cloud.project, "deleted": deleted })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{http::HeaderMap, routing::get, Router};
    use std::sync::{Arc, Mutex};

    type Blobs = Arc<Mutex<Vec<(String, Value)>>>;

    /// The backend's `/v1/sync/blobs`, two items to a page.
    async fn cloud_stub(blobs: Blobs) -> String {
        fn allowed(h: &HeaderMap) -> Result<(), (StatusCode, Json<Value>)> {
            match h.get("authorization").and_then(|v| v.to_str().ok()) {
                Some("Bearer t3pt_good") => Ok(()),
                Some("Bearer t3pt_free") => Err((StatusCode::FORBIDDEN, Json(json!({ "error": { "message": "Encrypted sync is part of the Basic plan" } })))),
                _ => Err((StatusCode::UNAUTHORIZED, Json(json!({ "error": { "message": "Invalid token" } })))),
            }
        }
        let (a, b, c) = (blobs.clone(), blobs.clone(), blobs);
        let app = Router::new().route(
            "/v1/sync/blobs",
            get(move |h: HeaderMap, Query(q): Query<HashMap<String, String>>| async move {
                allowed(&h)?;
                let all = a.lock().unwrap().clone();
                let start = q.get("after").map_or(0, |n| n.parse::<usize>().unwrap());
                let page: Vec<Value> = all.iter().skip(start).take(2).filter(|(p, _)| p == &q["projectId"]).map(|(_, v)| v.clone()).collect();
                Ok::<_, (StatusCode, Json<Value>)>(Json(json!({ "items": page, "next": (start + 2 < all.len()).then(|| (start + 2).to_string()) })))
            })
            .post(move |h: HeaderMap, Json(v): Json<Value>| async move {
                allowed(&h)?;
                let mut all = b.lock().unwrap();
                all.retain(|(_, old)| old["itemKey"] != v["itemKey"]);
                all.push((v["projectId"].as_str().unwrap().into(), v));
                Ok::<_, (StatusCode, Json<Value>)>((StatusCode::CREATED, Json(json!({}))))
            })
            .delete(move |h: HeaderMap, Json(v): Json<Value>| async move {
                allowed(&h)?;
                let mut all = c.lock().unwrap();
                let before = all.len();
                assert_eq!(v["mode"], "item");
                all.retain(|(_, old)| old["itemKey"] != v["itemKey"]);
                Ok::<_, (StatusCode, Json<Value>)>(Json(json!({ "deletedCount": before - all.len() })))
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        base
    }

    fn key(s: &str) -> VaultMasterKey {
        VaultMasterKey::from_input(s).unwrap()
    }

    fn cloud(base: &str, token: &str) -> Cloud {
        Cloud::new(base, Zeroizing::new(token.into()), "cloud-project".into()).unwrap()
    }

    fn sample() -> PoolContribution {
        let pid = ProjectId::new();
        let finding = Finding {
            id: t3rnel_power_testing_core::FindingId::new(),
            project_id: pid,
            run_id: t3rnel_power_testing_core::RunId::new(),
            cycle: Some(1),
            title: "Broken auth at https://secret.internal/admin for alice@corp.com".into(),
            description: "Endpoint accepted Bearer tok_secret_12345 without checking session cookie".into(),
            severity: Severity::Critical,
            status: FindingStatus::Confirmed,
            source: "protocol_inspector".into(),
            surface: None,
            state_fingerprint: None,
            repro: vec![],
            evidence: vec![],
            judge: None,
            flake: None,
            module: Some("auth".into()),
            claim_ids: vec![],
            owner_hint: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };

        contribution_from_finding(&finding, "web-provider")
    }

    #[test]
    fn what_leaves_the_machine_names_no_address_person_or_secret() {
        let c = sample();
        assert!(!c.pattern_title.contains("https://") && !c.pattern_title.contains("alice@corp.com"));
        assert!(!c.remediation_hint.contains("tok_secret_12345"));
        assert!(acceptable(&c));
    }

    #[tokio::test]
    async fn a_second_machine_with_the_same_key_reads_what_the_first_one_stored() {
        let blobs = Blobs::default();
        let base = cloud_stub(blobs.clone()).await;
        let mk = key("unit-test-master-key-material-32bytes!");
        let first = cloud(&base, "t3pt_good");
        for n in 0..5 {
            first.put(&format!("finding-{n}"), "web", &sample(), &mk).await.unwrap();
        }
        first.put("finding-3", "web", &sample(), &mk).await.unwrap();
        let sent = serde_json::to_string(&*blobs.lock().unwrap().iter().map(|(_, v)| v).collect::<Vec<_>>()).unwrap();
        assert!(!sent.contains("Broken auth") && !sent.contains("hint"), "{sent}");

        let second = cloud(&base, "t3pt_good");
        let items = second.items(None, true).await.unwrap();
        assert_eq!(items.len(), 5, "every page, each item once");
        assert!(items.iter().all(|i| second.open(i, &mk) == Some(sample())));
        assert!(second.open(&items[0], &key("another-master-key-of-another-person")).is_none());

        assert_eq!(second.delete(&DeleteFilter::Item { id: "finding-1".into() }).await.unwrap(), 1);
        assert_eq!(first.items(None, false).await.unwrap().len(), 4);
    }

    #[tokio::test]
    async fn says_what_the_cloud_said() {
        let base = cloud_stub(Blobs::default()).await;
        let mk = key("unit-test-master-key-material-32bytes!");
        let free = cloud(&base, "t3pt_free").put("finding-1", "web", &sample(), &mk).await.unwrap_err();
        assert_eq!(free.1, StatusCode::FORBIDDEN);
        assert!(free.0.to_string().contains("part of the Basic plan"));
        let wrong = cloud(&base, "nope").items(None, false).await.err().unwrap();
        assert_eq!(wrong.1, StatusCode::UNPROCESSABLE_ENTITY, "not a 401: the caller of the engine is signed in");
        let gone = cloud("http://127.0.0.1:9", "t3pt_good").items(None, false).await.err().unwrap();
        assert_eq!(gone.1, StatusCode::BAD_GATEWAY);
    }

    #[test]
    fn the_token_only_travels_encrypted() {
        let open = |base: &str| Cloud::new(base, Zeroizing::new("t".into()), "p".into()).is_ok();
        assert!(open("https://sync.example.com") && open("http://127.0.0.1:8787") && open("http://localhost:8787"));
        assert!(!open("http://sync.example.com") && !open("http://127.0.0.1.example.com") && !open("sync.example.com"));
    }

    #[test]
    fn deleting_says_exactly_what_and_only_in_one_project() {
        let read = |v: Value| serde_json::from_value::<DeleteFilter>(v);
        assert_eq!(read(json!({ "kind": "project" })).unwrap().scope("p"), json!({ "mode": "project", "projectId": "p" }));
        assert_eq!(read(json!({ "kind": "stack", "stack_tag": "web" })).unwrap().scope("p"), json!({ "mode": "stack", "projectId": "p", "stack": "web" }));
        let day = read(json!({ "kind": "date_range", "from": "2026-01-01T00:00:00Z", "to": "2026-01-02T00:00:00Z" })).unwrap();
        assert_eq!(day.scope("p")["toSec"], 1_767_312_000);
        for unclear in [json!({}), json!({ "kind": "all" }), json!({ "kind": "item" })] {
            assert!(read(unclear).is_err());
        }
    }
}
