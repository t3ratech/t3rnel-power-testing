//! Code emission, HTTP fetch, doc/observation/artefact/trace lookup, and isolated finding replay.

use super::{opt_any_str, req_str, RuntimeExecutor};
use crate::tools::names;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use t3rnel_power_testing_codegen::{lint_generated_test, worktree};
use t3rnel_power_testing_core::*;
use t3rnel_power_testing_gateway::{
    BridgeSpec, CdpDriver, DriverAction, FlutterWebDriver, GatewayDriverHandle,
    PlaywrightMcpDriver, RequestSpec, SessionBridgeDriver, SessionSpec, SurfaceDriver,
};
use t3rnel_power_testing_store::{self as store};

impl RuntimeExecutor {
    pub(crate) async fn try_execute_code(
        &self,
        tool: &str,
        args: &Value,
        secret_refs: &[String],
        target_hint: Option<&str>,
    ) -> Option<Result<Value, String>> {
        let res = match tool {
            names::EMIT_TEST_FILE => self.emit_test_file(args).await,
            names::FETCH_URL => self.exec_fetch_url(args, secret_refs, target_hint).await,
            names::RUN_SCANNER => self.exec_run_scanner(args).await,
            names::SEARCH_DOCS => self.exec_search_docs(args).await,
            names::GET_OBSERVATION => self.exec_get_observation(args).await,
            names::GET_ARTEFACT => self.exec_get_artefact(args).await,
            names::GET_CONTEXT => self.exec_get_context(args).await,
            names::GET_TRACE => self.exec_get_trace().await,
            names::REPLAY_FINDING => self.exec_replay_finding_tool(args).await,
            _ => return None,
        };
        Some(res)
    }

    async fn exec_run_scanner(&self, args: &Value) -> Result<Value, String> {
        let scanner_raw = req_str(args, "scanner")?;
        let kind = t3rnel_power_testing_gateway::ScannerKind::parse(&scanner_raw)
            .ok_or_else(|| format!("unknown scanner '{scanner_raw}'"))?;
        let target = req_str(args, "target")?;
        let (surface_id, env, _) = self.resolve_surface_and_target(args).await?;
        let prefer_docker = args
            .get("prefer_docker")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        let exec = t3rnel_power_testing_gateway::run_scanner(
            &t3rnel_power_testing_gateway::ScannerRequest {
                kind,
                target,
                environment: env,
                hostile_authorized: true, // Gateway already authorized scope/attestation
                timeout_secs: args.get("timeout_secs").and_then(|v| v.as_u64()),
                prefer_docker,
            },
        )
        .await?;

        let candidates = t3rnel_power_testing_gateway::to_core_findings(
            self.deps.project_id,
            self.deps.run_id,
            surface_id,
            &exec,
        );
        let mut recorded_ids = Vec::new();
        for mut finding in candidates {
            finding.cycle = Some(self.deps.cycle);
            if let Ok(recorded) = self.record_finding(&finding).await {
                recorded_ids.push(recorded["finding_id"].clone());
            }
        }

        Ok(json!({
            "scanner": kind.meta().id,
            "runner": exec.runner,
            "findings_count": exec.findings.len(),
            "recorded_finding_ids": recorded_ids,
            "duration_ms": exec.duration_ms,
        }))
    }

    async fn exec_fetch_url(
        &self,
        args: &Value,
        secret_refs: &[String],
        _target_hint: Option<&str>,
    ) -> Result<Value, String> {
        let url = req_str(args, "url")?;
        let (_, env, _) = self.resolve_surface_and_target(args).await?;
        let spec = build_request_spec(&url, args)?;
        let persona = spec.persona.clone();
        let host = url::Url::parse(&url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
            .unwrap_or_default();
        let resp = self
            .deps
            .http
            .send(
                self.deps.agent,
                self.deps.run_id,
                env,
                class_for_method(self.classify_tool(names::FETCH_URL), &spec.method),
                spec,
                secret_refs,
            )
            .await
            .map_err(|e| e.to_string())?;
        // Redacted before it is paged, so a token cannot straddle two pages.
        let mut text = resp.text();
        if let Some(p) = persona.as_deref() {
            if let Some(tok) = self.deps.http.raw_harness().bearer_for(p, &host).await {
                text = text.replace(&tok, "[persona-bearer-token]");
            }
        }
        let headers: serde_json::Map<String, Value> = resp
            .headers
            .iter()
            .filter(|(k, _)| REPORTED_RESPONSE_HEADERS.contains(&k.as_str()))
            .map(|(k, v)| (k.clone(), Value::String(v.clone())))
            .collect();
        let mut out = json!({
            "status": resp.status,
            "headers": headers,
        });
        for (key, value) in body_fields(&text, args.get("offset").and_then(Value::as_u64)) {
            out[key] = value;
        }
        if let Some(hint) = misplaced_persona_hint(args).or_else(|| client_rendered_hint(&text)) {
            out["note"] = json!(hint);
        }
        Ok(self.deps.http.redact_response(&out, secret_refs).await)
    }

    async fn exec_search_docs(&self, args: &Value) -> Result<Value, String> {
        let q = req_str(args, "query")?;
        let limit = args.get("limit").and_then(|v| v.as_i64()).unwrap_or(10);
        let hits = store::search_knowledge(&self.deps.store, self.deps.project_id, &q, limit)
            .await
            .map_err(|e| e.to_string())?;
        Ok(json!({"hits": hits}))
    }

    async fn exec_get_observation(&self, args: &Value) -> Result<Value, String> {
        let oid = opt_any_str(args, &["observation_id", "id"]).ok_or("observation_id required")?;
        let id = ObservationId::parse(&oid).map_err(|e| e.to_string())?;
        let o = store::observations::get(&self.deps.store, id)
            .await
            .map_err(|e| e.to_string())?;
        Ok(json!({"observation": o}))
    }

    async fn exec_get_artefact(&self, args: &Value) -> Result<Value, String> {
        let sha = req_str(args, "sha512")?;
        let bytes = self
            .deps
            .store
            .artefacts()
            .get(&sha)
            .map_err(|e| e.to_string())?;
        let text = String::from_utf8_lossy(&bytes)
            .chars()
            .take(50000)
            .collect::<String>();
        Ok(json!({"sha512": sha, "size": bytes.len(), "preview": text}))
    }

    async fn exec_get_context(&self, args: &Value) -> Result<Value, String> {
        let id = if let Some(cid) = opt_any_str(args, &["context_id", "id"]) {
            ContextId::parse(&cid).map_err(|e| e.to_string())?
        } else if let Some(cid) = self.deps.context_id {
            cid
        } else {
            return Err("context_id required".into());
        };
        let ctx = store::contexts::get(&self.deps.store, id)
            .await
            .map_err(|e| e.to_string())?;
        Ok(json!({"context": ctx}))
    }

    async fn exec_get_trace(&self) -> Result<Value, String> {
        let events = store::events::after(&self.deps.store, self.deps.run_id, 0, 500, None, None)
            .await
            .map_err(|e| e.to_string())?;
        Ok(json!({"events": events}))
    }

    async fn exec_replay_finding_tool(&self, args: &Value) -> Result<Value, String> {
        let fid = opt_any_str(args, &["finding_id", "id"]).ok_or("finding_id required")?;
        let id = FindingId::parse(&fid).map_err(|e| e.to_string())?;
        let f = store::findings::get(&self.deps.store, id)
            .await
            .map_err(|e| e.to_string())?
            .ok_or("finding not found")?;
        self.execute_replay_finding(&f).await
    }

    async fn execute_replay_finding(&self, finding: &Finding) -> Result<Value, String> {
        let (mut isolated_handle, surface_env) = self.open_isolated_replay(finding).await;
        let mut executed = Vec::new();
        let mut reproduced_signals = 0u32;

        for (idx, step) in finding.repro.iter().enumerate() {
            let trimmed = step.trim();
            let step_ok = self
                .run_replay_step(
                    isolated_handle.as_ref(),
                    surface_env,
                    trimmed,
                    &mut reproduced_signals,
                )
                .await;
            executed.push(json!({ "index": idx, "step": trimmed, "ok": step_ok }));
        }

        let mut fresh_observation_id = None;
        if let Some(handle) = isolated_handle.take() {
            if let Ok(snap) = handle.snapshot(self.deps.agent).await {
                if !snap.console_errors.is_empty() || !snap.failed_requests.is_empty() {
                    reproduced_signals += 1;
                }
                if let Some(sid) = finding.surface {
                    fresh_observation_id = self
                        .record_observation(sid, &snap, Some("judge-isolated"))
                        .await
                        .ok();
                }
            }
            let lost = handle.connection_lost();
            if let Err(e) = handle.close().await {
                tracing::debug!("isolated replay close error: {e}");
            }
            if lost {
                return Err("the browser of this replay was lost, so it says nothing about the \
                            finding; replay it again"
                    .into());
            }
        }

        self.emit(
            EventKind::AgentNote,
            json!({
                "replay_of": finding.id,
                "isolated_context": true,
                "steps": executed.len(),
                "reproduced_signals": reproduced_signals,
                "fresh_observation_id": fresh_observation_id,
            }),
        );

        Ok(json!({
            "finding_id": finding.id,
            "title": finding.title,
            "severity": finding.severity.as_str(),
            "isolated_context": true,
            "fresh_observation_id": fresh_observation_id,
            "reproduced_signals": reproduced_signals,
            "repro_steps": executed,
        }))
    }

    async fn open_isolated_replay(
        &self,
        finding: &Finding,
    ) -> (Option<GatewayDriverHandle>, EnvironmentTag) {
        let Some(sid) = finding.surface else {
            return (None, EnvironmentTag::Staging);
        };
        let Ok(Some(surface)) = store::misc::get_surface(&self.deps.store, sid).await else {
            return (None, EnvironmentTag::Staging);
        };
        let env = surface.env;
        if !surface.kind.is_web() {
            return (None, env);
        }
        let kind = surface.driver.unwrap_or_default();
        let raw_drv: Box<dyn SurfaceDriver + Send + Sync> = match kind {
            BrowserDriverKind::T3rnel => Box::new(SessionBridgeDriver::new(BridgeSpec::default())),
            BrowserDriverKind::PlaywrightMcp => Box::new(PlaywrightMcpDriver::new()),
            BrowserDriverKind::Cdp => Box::new(CdpDriver::new()),
            BrowserDriverKind::FlutterWeb => Box::new(FlutterWebDriver::new()),
        };
        let spec = SessionSpec {
            profile: format!("judge-replay-{}", self.deps.run_id),
            start_url: surface.base.clone(),
            ..Default::default()
        };
        let handle = GatewayDriverHandle::open(
            self.gateway.clone(),
            &surface,
            self.deps.run_id,
            self.deps.agent,
            raw_drv,
            spec,
        )
        .await
        .ok();
        (handle, env)
    }

    async fn run_replay_step(
        &self,
        handle: Option<&GatewayDriverHandle>,
        surface_env: EnvironmentTag,
        trimmed: &str,
        reproduced_signals: &mut u32,
    ) -> bool {
        let lower = trimmed.to_ascii_lowercase();
        if let Some(h) = handle {
            if let Some(url) = trimmed.strip_prefix("GET ").or_else(|| trimmed.strip_prefix("NAV ")) {
                return h
                    .act(
                        self.deps.agent,
                        DriverAction::Navigate {
                            url: url.trim().to_string(),
                        },
                    )
                    .await
                    .map(|r| r.ok)
                    .unwrap_or(false);
            }
            if lower.starts_with("http://") || lower.starts_with("https://") {
                return h
                    .act(
                        self.deps.agent,
                        DriverAction::Navigate {
                            url: trimmed.to_string(),
                        },
                    )
                    .await
                    .map(|r| r.ok)
                    .unwrap_or(false);
            }
            if let Some(target) = trimmed.strip_prefix("CLICK ") {
                return h
                    .act(
                        self.deps.agent,
                        DriverAction::ClickText {
                            text: target.trim().to_string(),
                        },
                    )
                    .await
                    .map(|r| r.ok)
                    .unwrap_or(false);
            }
            return h.snapshot(self.deps.agent).await.is_ok();
        }

        if lower.starts_with("get ") || lower.starts_with("post ") || lower.starts_with("http") {
            let parts: Vec<&str> = trimmed.split_whitespace().collect();
            let (method, url) = if parts.len() >= 2 {
                (parts[0].to_uppercase(), parts[1].to_string())
            } else {
                ("GET".into(), trimmed.to_string())
            };
            return match self
                .deps
                .http
                .send(
                    self.deps.agent,
                    self.deps.run_id,
                    surface_env,
                    ActionClass::Read,
                    RequestSpec {
                        method,
                        url,
                        headers: Default::default(),
                        body: None,
                        persona: None,
                        timeout_ms: Some(10_000),
                        follow_redirects: true,
                    },
                    &[],
                )
                .await
            {
                Ok(resp) => {
                    if resp.status >= 500 || resp.status == 0 {
                        *reproduced_signals += 1;
                    }
                    resp.status < 500
                }
                Err(_) => false,
            };
        }
        true
    }

    async fn emit_test_file(&self, args: &Value) -> Result<Value, String> {
        let rel_path_raw =
            opt_any_str(args, &["rel_path", "path"]).ok_or_else(|| "rel_path required".to_string())?;
        let rel_path = PathBuf::from(&rel_path_raw);
        worktree::validate_test_path(&rel_path).map_err(|e| e.to_string())?;

        let name = opt_any_str(args, &["name"]).unwrap_or_else(|| {
            rel_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("generated.spec.ts")
                .to_string()
        });
        let emitter_str =
            opt_any_str(args, &["emitter", "framework"]).unwrap_or_else(|| "playwright".into());
        let emitter = EmitterKind::parse(&emitter_str).unwrap_or(EmitterKind::Playwright);
        let content = args
            .get("content")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "content required".to_string())?;

        let lint = lint_generated_test(content);
        if !lint.passed {
            return Err(format!(
                "generated test rejected by linter: {}",
                lint.errors.join("; ")
            ));
        }

        let project_repo_root: Option<String> =
            store::projects::get(&self.deps.store, self.deps.project_id)
                .await
                .map_err(|e| e.to_string())?
                .and_then(|p| serde_json::from_value::<store::projects::ProjectConfig>(p.config).ok())
                .and_then(|cfg| cfg.repo_roots.into_iter().find(|r| !r.trim().is_empty()));

        let artefact = self
            .deps
            .store
            .artefacts()
            .put(content.as_bytes(), "text/plain")
            .map_err(|e| e.to_string())?;

        let mut committed_branch = None;
        let mut commit_sha = None;
        let recorded_repo_path = if let Some(ref root) = project_repo_root {
            let wt = worktree::prepare_worktree(Path::new(root), &self.deps.run_id.to_string())
                .map_err(|e| e.to_string())?;
            let commit_msg = format!("test(t3pt): add {}", rel_path.display());
            let commit_res = worktree::write_confined_and_commit(
                &wt,
                &[(rel_path.clone(), content.to_string())],
                &commit_msg,
                true,
            )
            .map_err(|e| e.to_string())?;
            committed_branch = Some(commit_res.branch);
            commit_sha = commit_res.commit_sha;
            root.clone()
        } else {
            String::new()
        };

        let t = store::CompiledTest {
            project_id: self.deps.project_id,
            name,
            emitter,
            repo_path: recorded_repo_path,
            rel_path: rel_path_raw,
            claim_ids: args
                .get("claim_ids")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().and_then(|s| ClaimId::parse(s).ok()))
                        .collect()
                })
                .unwrap_or_default(),
            journey_id: args
                .get("journey_id")
                .and_then(|v| v.as_str())
                .and_then(|s| JourneyId::parse(s).ok()),
            sabotage_passed: false,
        };
        let id = store::insert_test(&self.deps.store, &t)
            .await
            .map_err(|e| e.to_string())?;
        self.emit(
            EventKind::TestAuthored,
            json!({
                "test_id": id,
                "artefact_sha": artefact.sha512,
                "branch": committed_branch,
                "commit_sha": commit_sha,
            }),
        );
        Ok(json!({
            "test_id": id,
            "artefact_sha": artefact.sha512,
            "branch": committed_branch,
            "commit_sha": commit_sha,
        }))
    }
}

/// Response headers worth showing an agent: content negotiation, auth challenges, redirects,
/// caching, CORS and the security headers inspectors judge. Cookies are reported by name only
/// through the persona jar, never echoed.
/// Characters of a response body returned per call.
const BODY_PAGE: usize = 20000;

/// What `fetch_url` returns of a response body: one page of it, saying how to read on.
/// An OpenAPI document too long for one page is listed as its operations instead, so
/// every endpoint is seen; passing `offset` reads the document itself.
fn body_fields(text: &str, offset: Option<u64>) -> serde_json::Map<String, Value> {
    let total = text.chars().count();
    let mut out = serde_json::Map::new();
    if offset.is_none() && total > BODY_PAGE {
        if let Some(operations) = openapi_operations(text) {
            out.insert("openapi_operations".into(), json!(operations));
            out.insert(
                "more".into(),
                json!({"total_chars": total, "note": "every operation is listed; pass `offset` (0, 20000, ...) to read the document's schemas"}),
            );
            return out;
        }
    }
    let from = usize::try_from(offset.unwrap_or(0)).unwrap_or(usize::MAX);
    out.insert("body".into(), json!(text.chars().skip(from).take(BODY_PAGE).collect::<String>()));
    let next = from.saturating_add(BODY_PAGE);
    if next < total {
        out.insert(
            "more".into(),
            json!({"total_chars": total, "next_offset": next, "note": "cut here: call again with `offset` to read on"}),
        );
    }
    out
}

/// "METHOD path - summary" for every operation of an OpenAPI/Swagger JSON document.
fn openapi_operations(text: &str) -> Option<Vec<String>> {
    let doc: Value = serde_json::from_str(text).ok()?;
    doc.get("openapi").or_else(|| doc.get("swagger"))?;
    let mut operations = Vec::new();
    for (path, item) in doc.get("paths")?.as_object()? {
        for (method, op) in item.as_object()? {
            if !matches!(method.as_str(), "get" | "post" | "put" | "patch" | "delete" | "head" | "options") {
                continue;
            }
            let summary: String = op
                .get("summary")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .chars()
                .take(60)
                .collect();
            let dash = if summary.is_empty() { "" } else { " - " };
            operations.push(format!("{} {path}{dash}{summary}", method.to_ascii_uppercase()));
        }
    }
    Some(operations)
}

const REPORTED_RESPONSE_HEADERS: &[&str] = &[
    "content-type",
    "content-length",
    "location",
    "www-authenticate",
    "cache-control",
    "retry-after",
    "x-ratelimit-remaining",
    "access-control-allow-origin",
    "access-control-allow-credentials",
    "access-control-allow-methods",
    "content-security-policy",
    "strict-transport-security",
    "x-frame-options",
    "x-content-type-options",
    "referrer-policy",
    "permissions-policy",
    "x-request-id",
];

/// Build a harness request from `fetch_url` arguments: method (default GET), string headers,
/// a JSON body (sent as application/json) or a raw string body, and an optional persona.
fn build_request_spec(url: &str, args: &Value) -> Result<RequestSpec, String> {
    let method = args
        .get("method")
        .and_then(Value::as_str)
        .map(|m| m.trim().to_ascii_uppercase())
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| "GET".into());
    if !method.bytes().all(|b| b.is_ascii_uppercase()) {
        return Err(format!("invalid HTTP method '{method}'"));
    }
    let mut spec = RequestSpec::get(url);
    spec.method = method;
    if let Some(h) = args.get("headers").and_then(Value::as_object) {
        for (k, v) in h {
            let v = v
                .as_str()
                .ok_or_else(|| format!("header '{k}' must be a string"))?;
            spec = spec.with_header(k.as_str(), v);
        }
    }
    match args.get("body") {
        None | Some(Value::Null) => {}
        Some(Value::String(t)) => spec.body = Some(t.as_bytes().to_vec()),
        Some(v) => {
            spec.body = Some(serde_json::to_vec(v).map_err(|e| e.to_string())?);
            if !spec.headers.contains_key("content-type") {
                spec = spec.with_header("content-type", "application/json");
            }
        }
    }
    if let Some(p) = args.get("persona").and_then(Value::as_str).filter(|p| !p.trim().is_empty()) {
        spec = spec.with_persona(p.trim());
    }
    Ok(spec)
}

/// A request that can change server state is at least a write, whatever the tool default.
fn class_for_method(base: ActionClass, method: &str) -> ActionClass {
    let safe = matches!(method, "GET" | "HEAD" | "OPTIONS");
    if !safe && base == ActionClass::Read {
        ActionClass::Write
    } else {
        base
    }
}

#[cfg(test)]
mod fetch_spec_tests {
    use super::*;

    #[test]
    fn json_body_sets_method_content_type_and_persona() {
        let args = json!({
            "url": "https://t.example/api/v1/auth/login",
            "method": "post",
            "body": {"email": "{{vault:persona.customer/email}}"},
            "persona": "customer"
        });
        let spec = build_request_spec("https://t.example/api/v1/auth/login", &args).unwrap();
        assert_eq!(spec.method, "POST");
        assert_eq!(spec.headers.get("content-type").map(String::as_str), Some("application/json"));
        assert_eq!(spec.persona.as_deref(), Some("customer"));
        let body: Value = serde_json::from_slice(spec.body.as_deref().unwrap()).unwrap();
        assert_eq!(body["email"], "{{vault:persona.customer/email}}");
    }

    #[test]
    fn plain_get_has_no_body_and_rejects_bad_method() {
        let spec = build_request_spec("https://t.example/", &json!({})).unwrap();
        assert_eq!(spec.method, "GET");
        assert!(spec.body.is_none());
        assert!(build_request_spec("https://t.example/", &json!({"method": "G E T"})).is_err());
        assert!(build_request_spec("https://t.example/", &json!({"headers": {"x": 1}})).is_err());
    }

    #[test]
    fn unsafe_methods_are_writes() {
        assert_eq!(class_for_method(ActionClass::Read, "POST"), ActionClass::Write);
        assert_eq!(class_for_method(ActionClass::Read, "GET"), ActionClass::Read);
        assert_eq!(class_for_method(ActionClass::Hostile, "DELETE"), ActionClass::Hostile);
    }
}

/// The text a reader would see in raw HTML: everything outside tags, scripts,
/// styles and noscript blocks, whitespace collapsed.
fn visible_text_len(html: &str) -> usize {
    let lower = html.to_ascii_lowercase();
    let mut out = 0usize;
    let mut i = 0usize;
    let bytes = lower.as_bytes();
    let mut last_space = true;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            let skip_block = ["script", "style", "noscript"].iter().find_map(|tag| {
                lower[i + 1..].starts_with(tag).then(|| format!("</{tag}"))
            });
            if let Some(close) = skip_block {
                i = lower[i..].find(&close).map(|p| i + p + close.len()).unwrap_or(bytes.len());
            }
            i = lower[i..].find('>').map(|p| i + p + 1).unwrap_or(bytes.len());
            last_space = true;
            continue;
        }
        let c = bytes[i];
        if c.is_ascii_whitespace() {
            if !last_space {
                out += 1;
                last_space = true;
            }
        } else {
            out += 1;
            last_space = false;
        }
        i += 1;
    }
    out
}

/// `persona` written inside the body signs nothing in, and the reply only says "not signed in".
fn misplaced_persona_hint(args: &Value) -> Option<&'static str> {
    (args.get("persona").is_none() && args["body"].get("persona").is_some()).then_some(
        "`persona` was inside `body`, so this request went out signed out. Pass `persona` beside \
         `url` to use that persona's session.",
    )
}

/// Raw HTML of a client-rendered page (scripts and next to no text) is not what
/// users see: agents read the empty shell and reported pages with no content.
pub(crate) fn client_rendered_hint(body: &str) -> Option<&'static str> {
    let head = body.trim_start().get(..200).unwrap_or(body.trim_start()).to_ascii_lowercase();
    if !(head.starts_with("<!doctype html") || head.contains("<html")) {
        return None;
    }
    let scripts = body.to_ascii_lowercase().matches("<script").count();
    (scripts > 0 && visible_text_len(body) < 200).then_some(
        "This HTML is a client-rendered shell: its content is built by scripts in the browser. \
         Use nav and snapshot to see the page users see before judging its content.",
    )
}

#[cfg(test)]
mod body_fields_tests {
    use super::{body_fields, misplaced_persona_hint, BODY_PAGE};
    use serde_json::json;

    #[test]
    fn a_persona_inside_the_body_is_pointed_out() {
        assert!(misplaced_persona_hint(&json!({"url": "u", "body": {"persona": "admin"}})).is_some());
        assert!(misplaced_persona_hint(&json!({"url": "u", "persona": "admin", "body": {"persona": "x"}})).is_none());
        assert!(misplaced_persona_hint(&json!({"url": "u", "body": "text"})).is_none());
        assert!(misplaced_persona_hint(&json!({"url": "u"})).is_none());
    }

    #[test]
    fn a_long_body_is_read_in_pages() {
        let long = "a".repeat(BODY_PAGE) + "tail";
        let first = body_fields(&long, None);
        assert_eq!(first["body"].as_str().unwrap().len(), BODY_PAGE);
        assert_eq!(first["more"]["next_offset"], BODY_PAGE);
        let rest = body_fields(&long, Some(BODY_PAGE as u64));
        assert_eq!(rest["body"], "tail");
        assert!(rest.get("more").is_none());
    }

    /// The API inventory task died re-fetching the same first page of `openapi.json`.
    #[test]
    fn a_long_openapi_document_lists_every_operation() {
        let paths: serde_json::Map<_, _> = (0..300)
            .map(|i| (format!("/api/v1/thing{i}"), json!({"get": {"summary": "x".repeat(60)}, "post": {}, "parameters": []})))
            .collect();
        let spec = json!({"openapi": "3.0.0", "paths": paths}).to_string();
        let listed = body_fields(&spec, None);
        let ops = listed["openapi_operations"].as_array().unwrap();
        assert_eq!(ops.len(), 600, "every method of every path, and nothing that is not a method");
        assert!(ops.iter().any(|o| o == "POST /api/v1/thing299"));
        assert!(!listed.contains_key("body"));
        // Asking for an offset reads the document itself.
        assert!(body_fields(&spec, Some(0))["body"].as_str().unwrap().starts_with('{'));
    }
}

#[cfg(test)]
mod client_rendered_tests {
    use super::*;

    #[test]
    fn a_script_shell_gets_the_browser_hint() {
        let shell = "<!DOCTYPE html><html><head><title>Shop</title><script src=a.js></script>\
                     <style>.x{}</style></head><body><main id=main></main>\
                     <script>render()</script></body></html>";
        assert!(client_rendered_hint(shell).is_some());
    }

    #[test]
    fn server_rendered_pages_and_non_html_get_none() {
        let text = "word ".repeat(60);
        let page = format!("<html><body><script>x()</script><p>{text}</p></body></html>");
        assert!(client_rendered_hint(&page).is_none());
        assert!(client_rendered_hint("{\"ok\":true}").is_none());
        assert!(client_rendered_hint("<html><body><p>hi</p></body></html>").is_none());
    }

    #[test]
    fn script_bodies_do_not_count_as_visible_text() {
        let big_script = format!("<html><script>{}</script><p>hi</p></html>", "a".repeat(5000));
        assert_eq!(visible_text_len(&big_script), 2);
    }
}
