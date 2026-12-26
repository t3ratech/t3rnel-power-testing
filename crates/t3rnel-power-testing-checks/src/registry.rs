//! Check registry and execution context dispatching across all check families.

use crate::catalogue::CheckDef;
use crate::families::*;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use t3rnel_power_testing_core::*;

pub struct CheckContext {
    pub observation: Option<Observation>,
    pub surface_kind: Option<SurfaceKind>,
    pub capabilities: BTreeMap<String, bool>,
    pub artefacts: HashMap<String, String>,
    pub extras: HashMap<String, Value>,
}

impl CheckContext {
    pub fn new() -> Self {
        Self {
            observation: None,
            surface_kind: None,
            capabilities: BTreeMap::new(),
            artefacts: HashMap::new(),
            extras: HashMap::new(),
        }
    }

    pub fn with_surface_kind(mut self, kind: SurfaceKind) -> Self {
        self.surface_kind = Some(kind);
        self
    }

    pub fn with_capabilities(mut self, caps: BTreeMap<String, bool>) -> Self {
        self.capabilities = caps;
        self
    }

    pub fn artefact_text(&self, role: &str) -> Option<&str> {
        self.artefacts.get(role).map(|s| s.as_str())
    }

    pub fn extra(&self, key: &str) -> Option<&Value> {
        self.extras.get(key)
    }
}

impl Default for CheckContext {
    fn default() -> Self {
        Self::new()
    }
}

pub fn run_check(def: &CheckDef, ctx: &CheckContext) -> CheckResult {
    use CheckKind::*;
    if !def.surfaces.is_empty() {
        if let Some(sk) = &ctx.surface_kind {
            if !def
                .surfaces
                .iter()
                .any(|s| sk.as_str() == s || sk.as_str().starts_with(s))
            {
                return CheckResult::untestable(
                    &def.id,
                    format!("check not applicable to surface '{}'", sk.as_str()),
                );
            }
        }
    }
    if let Some(reason) = missing_capability_reason(def, ctx) {
        return CheckResult::untestable(&def.id, reason);
    }
    match def.kind {
        Judgement => CheckResult::untestable(&def.id, "judgement check — inspector domain"),
        Hybrid => hybrid_placeholder(def, ctx),
        Deterministic => deterministic(def, ctx),
    }
}

fn missing_capability_reason(def: &CheckDef, ctx: &CheckContext) -> Option<String> {
    let needed = def.needs_artefact.as_deref()?;
    if ctx.artefacts.contains_key(needed) {
        return None;
    }
    let req_cap = match needed {
        "timing" | "computed_styles" => "can_evaluate",
        "dom_compressed" | "scripts" => "can_snapshot",
        "response_headers" | "network_summary" => "can_inspect_network",
        _ => return None,
    };
    if ctx.capabilities.get(req_cap) == Some(&false) {
        return Some(format!(
            "driver lacks capability '{}' required for '{}' telemetry",
            req_cap, needed
        ));
    }
    None
}

fn deterministic(def: &CheckDef, ctx: &CheckContext) -> CheckResult {
    match def.id.0.as_str() {
        "UX-001" => ux_title(def, ctx),
        "UX-002" => ux_heading(def, ctx),
        "UX-010" => ux_horizontal_scroll(def, ctx),
        "PRES-001" => pres_broken_images(def, ctx),
        "PRES-002" => pres_placeholder_text(def, ctx),
        "PRES-003" => pres_broken_links(def, ctx),
        "A11Y-001" => a11y_images_alt(def, ctx),
        "A11Y-002" => a11y_input_labels(def, ctx),
        "A11Y-003" => a11y_button_names(def, ctx),
        "A11Y-005" => a11y_touch_targets(def, ctx),
        "A11Y-006" => a11y_heading_order(def, ctx),
        "A11Y-007" => a11y_lang_attr(def, ctx),
        "A11Y-009" => a11y_aria_valid(def, ctx),
        "A11Y-010" => a11y_skip_link(def, ctx),
        "I18N-001" => i18n_raw_keys(def, ctx),
        "I18N-002" => i18n_rtl_dir(def, ctx),
        "SEO-001" => seo_meta_description(def, ctx),
        "SEO-002" => seo_opengraph(def, ctx),
        "SEO-003" => seo_canonical(def, ctx),
        "LEGAL-001" => legal_privacy(def, ctx),
        "LEGAL-002" => legal_terms(def, ctx),
        "NET-001" => ux_failed_requests(def, ctx),
        "NET-002" => ux_console_errors(def, ctx),
        "NET-003" => net_mixed_content(def, ctx),
        "NET-004" => net_response_times(def, ctx),
        "NET-005" => net_security_headers(def, ctx),
        "NET-006" => net_tls_valid(def, ctx),
        "API-001" => api_json_conformance(def, ctx),
        "API-002" => api_error_shape(def, ctx),
        "API-004" => api_auth_required(def, ctx),
        "API-005" => api_rate_limit_headers(def, ctx),
        "SEC-001" => sec_no_secrets(def, ctx),
        "SEC-002" => sec_no_url_tokens(def, ctx),
        "SEC-003" => sec_clickjacking(def, ctx),
        "SEC-004" => sec_password_and_inline(def, ctx),
        "PERF-001" => perf_metric(def, ctx, "lcp_ms", 2500.0),
        "PERF-002" => perf_metric(def, ctx, "cls", 0.1),
        "PERF-003" => perf_metric(def, ctx, "tbt_ms", 200.0),
        _ => CheckResult::untestable(&def.id, format!("no deterministic impl for {} yet", def.id.0)),
    }
}

pub fn run_many(defs: &[CheckDef], ctx: &CheckContext) -> Vec<CheckResult> {
    defs.iter().map(|d| run_check(d, ctx)).collect()
}

pub struct Registry {
    defs: Vec<CheckDef>,
}

impl Registry {
    pub fn new() -> Self {
        Self {
            defs: crate::catalogue::catalogue(),
        }
    }

    pub fn get(&self, id: &str) -> Option<&CheckDef> {
        self.defs.iter().find(|d| d.id.0 == id)
    }

    pub fn all(&self) -> &[CheckDef] {
        &self.defs
    }

    pub fn resolve(&self, ids: &[CheckId]) -> Vec<CheckDef> {
        let mut out = Vec::new();
        for id in ids {
            if let Some(d) = self.get(&id.0) {
                out.push(d.clone());
            } else {
                let fam = crate::catalogue::family(id.family());
                if !fam.is_empty() {
                    out.extend(fam);
                }
            }
        }
        out
    }
}

impl Default for Registry {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod d5_capability_tests {
    use super::*;
    use chrono::Utc;

    fn obs(url: &str) -> Observation {
        Observation {
            id: ObservationId::new(),
            run_id: RunId::new(),
            surface_id: SurfaceId::new(),
            url: url.into(),
            state_fingerprint: "fp-1".into(),
            persona: None,
            theme: None,
            locale: None,
            viewport: None,
            build: BuildIdentity::default(),
            artefacts: vec![],
            summary: ObservationSummary::default(),
            captured_at: Utc::now(),
        }
    }

    #[test]
    fn missing_capability_emits_explicit_untestable() {
        let reg = Registry::new();
        let def = reg.get("A11Y-005").expect("A11Y-005");
        let mut caps = BTreeMap::new();
        caps.insert("can_snapshot".into(), false);
        let mut ctx = CheckContext::new().with_capabilities(caps);
        ctx.observation = Some(obs("https://app.example.com"));
        let res = run_check(def, &ctx);
        assert_eq!(res.verdict, ClaimVerdict::Untestable);
        assert!(res.detail.contains("can_snapshot"));
    }

    #[test]
    fn https_mixed_content_and_secrets_never_false_pass_when_artefacts_missing() {
        let reg = Registry::new();
        let mut ctx = CheckContext::new();
        ctx.observation = Some(obs("https://app.example.com"));

        let net_res = run_check(reg.get("NET-003").expect("NET-003"), &ctx);
        assert_eq!(net_res.verdict, ClaimVerdict::Untestable);

        let sec_res = run_check(reg.get("SEC-001").expect("SEC-001"), &ctx);
        assert_eq!(sec_res.verdict, ClaimVerdict::Untestable);
    }
}
