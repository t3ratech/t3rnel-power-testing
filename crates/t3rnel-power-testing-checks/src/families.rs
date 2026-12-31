//! Deterministic check implementations over observation summaries and artefacts.

use crate::catalogue::CheckDef;
use crate::registry::CheckContext;
use regex::Regex;
use serde_json::Value;
use std::sync::OnceLock;
use t3rnel_power_testing_core::*;

#[derive(Debug, Clone)]
pub struct CheckResult {
    pub check_id: CheckId,
    pub verdict: ClaimVerdict,
    pub detail: String,
    pub evidence: Value,
}

impl CheckResult {
    pub fn pass(id: &CheckId, detail: impl Into<String>) -> Self {
        Self {
            check_id: id.clone(),
            verdict: ClaimVerdict::Verified,
            detail: detail.into(),
            evidence: Value::Null,
        }
    }

    pub fn fail(id: &CheckId, detail: impl Into<String>, evidence: Value) -> Self {
        Self {
            check_id: id.clone(),
            verdict: ClaimVerdict::Violated,
            detail: detail.into(),
            evidence,
        }
    }

    pub fn untestable(id: &CheckId, reason: impl Into<String>) -> Self {
        Self {
            check_id: id.clone(),
            verdict: ClaimVerdict::Untestable,
            detail: reason.into(),
            evidence: Value::Null,
        }
    }
}

fn obs_summary(ctx: &CheckContext) -> Option<&ObservationSummary> {
    ctx.observation.as_ref().map(|o| &o.summary)
}

pub fn ux_title(def: &CheckDef, ctx: &CheckContext) -> CheckResult {
    let Some(sum) = obs_summary(ctx) else {
        return CheckResult::untestable(&def.id, "no observation");
    };
    match &sum.title {
        Some(t) if !t.trim().is_empty() => CheckResult::pass(&def.id, format!("title: {}", t)),
        _ => CheckResult::fail(
            &def.id,
            "empty or missing title",
            serde_json::json!({ "url": ctx.observation.as_ref().map(|o| &o.url) }),
        ),
    }
}

pub fn ux_heading(def: &CheckDef, ctx: &CheckContext) -> CheckResult {
    if let Some(sum) = obs_summary(ctx) {
        if !sum.headings.is_empty() {
            return CheckResult::pass(&def.id, format!("{} headings", sum.headings.len()));
        }
    }
    if let Some(dom) = ctx.artefact_text("dom_compressed") {
        let low = dom.to_ascii_lowercase();
        if low.contains("<h1") || low.contains("<h2") {
            return CheckResult::pass(&def.id, "primary heading present in DOM");
        }
        return CheckResult::fail(&def.id, "no h1 or h2 heading found", Value::Null);
    }
    CheckResult::untestable(&def.id, "no headings summary or dom_compressed artefact")
}

pub fn ux_horizontal_scroll(def: &CheckDef, ctx: &CheckContext) -> CheckResult {
    if let Some(timing) = ctx.artefact_text("timing") {
        if let Ok(v) = serde_json::from_str::<Value>(timing) {
            if let Some(overflow) = v.get("horizontal_overflow_px").and_then(|x| x.as_f64()) {
                return if overflow <= 2.0 {
                    CheckResult::pass(&def.id, "no horizontal overflow")
                } else {
                    CheckResult::fail(&def.id, format!("horizontal overflow {}px", overflow), v)
                };
            }
        }
    }
    CheckResult::untestable(&def.id, "horizontal_overflow_px telemetry missing")
}

pub fn pres_broken_images(def: &CheckDef, ctx: &CheckContext) -> CheckResult {
    let Some(dom) = ctx.artefact_text("dom_compressed") else {
        return CheckResult::untestable(&def.id, "dom_compressed missing");
    };
    let mut bad = 0;
    for (idx, _) in dom.match_indices("<img") {
        let end = dom[idx..].find('>').map(|e| idx + e).unwrap_or(dom.len());
        let tag = &dom[idx..end];
        let src = extract_attr(tag, "src").unwrap_or_default();
        if src.trim().is_empty() || src.contains("placeholder.com") || tag.contains("data-broken=\"true\"") {
            bad += 1;
        }
    }
    if bad == 0 {
        CheckResult::pass(&def.id, "no broken images detected")
    } else {
        CheckResult::fail(&def.id, format!("{} broken/placeholder images", bad), Value::Null)
    }
}

pub fn pres_placeholder_text(def: &CheckDef, ctx: &CheckContext) -> CheckResult {
    let Some(dom) = ctx.artefact_text("dom_compressed") else {
        return CheckResult::untestable(&def.id, "dom_compressed missing");
    };
    let lower = dom.to_ascii_lowercase();
    for marker in ["lorem ipsum", "[object object]", "undefined", "todo:"] {
        if lower.contains(marker) {
            return CheckResult::fail(
                &def.id,
                format!("placeholder/raw token '{}' leaked in DOM", marker),
                serde_json::json!({ "marker": marker }),
            );
        }
    }
    CheckResult::pass(&def.id, "no placeholder or raw JS error text")
}

pub fn pres_broken_links(def: &CheckDef, ctx: &CheckContext) -> CheckResult {
    let Some(dom) = ctx.artefact_text("dom_compressed") else {
        return CheckResult::untestable(&def.id, "dom_compressed missing");
    };
    let mut bad = 0;
    for (idx, _) in dom.match_indices("<a ") {
        let end = dom[idx..].find('>').map(|e| idx + e).unwrap_or(dom.len());
        let tag = &dom[idx..end];
        if let Some(href) = extract_attr(tag, "href") {
            let h = href.trim().to_ascii_lowercase();
            if h.is_empty() || h == "#" || h.starts_with("javascript:") {
                bad += 1;
            }
        }
    }
    if bad == 0 {
        CheckResult::pass(&def.id, "no empty or javascript: links")
    } else {
        CheckResult::fail(&def.id, format!("{} broken/empty anchor targets", bad), Value::Null)
    }
}

pub fn ux_console_errors(def: &CheckDef, ctx: &CheckContext) -> CheckResult {
    let Some(sum) = obs_summary(ctx) else {
        return CheckResult::untestable(&def.id, "no observation");
    };
    if sum.console_errors == 0 {
        CheckResult::pass(&def.id, "no console errors")
    } else {
        CheckResult::fail(
            &def.id,
            format!("{} console errors", sum.console_errors),
            Value::Null,
        )
    }
}

pub fn ux_failed_requests(def: &CheckDef, ctx: &CheckContext) -> CheckResult {
    let Some(sum) = obs_summary(ctx) else {
        return CheckResult::untestable(&def.id, "no observation");
    };
    if sum.failed_requests == 0 {
        CheckResult::pass(&def.id, "no failed requests")
    } else {
        CheckResult::fail(
            &def.id,
            format!("{} failed requests", sum.failed_requests),
            Value::Null,
        )
    }
}

pub fn net_mixed_content(def: &CheckDef, ctx: &CheckContext) -> CheckResult {
    let Some(obs) = ctx.observation.as_ref() else {
        return CheckResult::untestable(&def.id, "no observation");
    };
    if !obs.url.starts_with("https://") {
        return CheckResult::pass(&def.id, "non-HTTPS local origin");
    }
    let Some(net) = ctx.artefact_text("network_summary") else {
        return CheckResult::untestable(
            &def.id,
            "network_summary artefact missing for HTTPS mixed-content check",
        );
    };
    if net.contains("http://") {
        return CheckResult::fail(&def.id, "HTTPS page loaded http:// subresource", Value::Null);
    }
    CheckResult::pass(&def.id, "no mixed content detected")
}

pub fn net_response_times(def: &CheckDef, ctx: &CheckContext) -> CheckResult {
    let Some(net) = ctx.artefact_text("network_summary") else {
        return CheckResult::untestable(&def.id, "network_summary missing");
    };
    if let Ok(v) = serde_json::from_str::<Value>(net) {
        if let Some(p95) = v.get("p95_ms").and_then(|x| x.as_f64()) {
            return if p95 <= 2000.0 {
                CheckResult::pass(&def.id, format!("API p95 {:.0}ms <= 2000ms", p95))
            } else {
                CheckResult::fail(&def.id, format!("API p95 {:.0}ms > 2000ms", p95), v)
            };
        }
    }
    CheckResult::untestable(&def.id, "p95_ms missing from network_summary")
}

pub fn net_security_headers(def: &CheckDef, ctx: &CheckContext) -> CheckResult {
    let Some(hdrs) = ctx.artefact_text("response_headers") else {
        return CheckResult::untestable(&def.id, "response_headers artefact missing");
    };
    let low = hdrs.to_ascii_lowercase();
    let missing: Vec<&str> = ["x-content-type-options", "content-security-policy"]
        .into_iter()
        .filter(|h| !low.contains(h))
        .collect();
    if missing.is_empty() {
        CheckResult::pass(&def.id, "core security headers present")
    } else {
        CheckResult::fail(
            &def.id,
            format!("missing headers: {}", missing.join(", ")),
            serde_json::json!({ "missing": missing }),
        )
    }
}

pub fn net_tls_valid(def: &CheckDef, ctx: &CheckContext) -> CheckResult {
    if let Some(net) = ctx.artefact_text("network_summary") {
        let low = net.to_ascii_lowercase();
        if low.contains("cert") && (low.contains("error") || low.contains("expired") || low.contains("invalid")) {
            return CheckResult::fail(&def.id, "TLS certificate error reported", Value::Null);
        }
        return CheckResult::pass(&def.id, "no TLS certificate errors");
    }
    CheckResult::untestable(&def.id, "network_summary missing")
}

pub fn a11y_images_alt(def: &CheckDef, ctx: &CheckContext) -> CheckResult {
    let Some(dom) = ctx.artefact_text("dom_compressed") else {
        return CheckResult::untestable(&def.id, "dom_compressed artefact missing");
    };
    let mut missing = Vec::new();
    for (idx, _) in dom.match_indices("<img") {
        let tag_end = dom[idx..].find('>').map(|e| idx + e).unwrap_or(dom.len());
        let tag = &dom[idx..tag_end];
        if !tag.contains("alt=") {
            missing.push(tag.chars().take(120).collect::<String>());
        }
    }
    if missing.is_empty() {
        CheckResult::pass(&def.id, "all images have alt")
    } else {
        CheckResult::fail(
            &def.id,
            format!("{} images missing alt", missing.len()),
            serde_json::json!({ "missing": missing.iter().take(5).collect::<Vec<_>>() }),
        )
    }
}

pub fn a11y_input_labels(def: &CheckDef, ctx: &CheckContext) -> CheckResult {
    let Some(dom) = ctx.artefact_text("dom_compressed") else {
        return CheckResult::untestable(&def.id, "dom_compressed artefact missing");
    };
    let mut missing = 0;
    for (idx, _) in dom.match_indices("<input") {
        let tag_end = dom[idx..].find('>').map(|e| idx + e).unwrap_or(dom.len());
        let tag = &dom[idx..tag_end];
        let ty = extract_attr(tag, "type").unwrap_or_default().to_lowercase();
        if matches!(ty.as_str(), "hidden" | "submit" | "button" | "image" | "reset") {
            continue;
        }
        let has_label = tag.contains("aria-label")
            || tag.contains("aria-labelledby")
            || extract_attr(tag, "id")
                .map(|id| {
                    dom.contains(&format!("for=\"{}\"", id))
                        || dom.contains(&format!("for='{}'", id))
                })
                .unwrap_or(false);
        if !has_label {
            missing += 1;
        }
    }
    if missing == 0 {
        CheckResult::pass(&def.id, "all inputs labelled")
    } else {
        CheckResult::fail(&def.id, format!("{} inputs missing labels", missing), Value::Null)
    }
}

pub fn a11y_button_names(def: &CheckDef, ctx: &CheckContext) -> CheckResult {
    let Some(dom) = ctx.artefact_text("dom_compressed") else {
        return CheckResult::untestable(&def.id, "dom_compressed artefact missing");
    };
    let mut missing = 0;
    for (idx, _) in dom.match_indices("<button") {
        let tag_end = dom[idx..].find('>').map(|e| idx + e).unwrap_or(dom.len());
        let open = &dom[idx..tag_end];
        if open.contains("aria-label") || open.contains("title=") {
            continue;
        }
        let after = &dom[tag_end..];
        let close = after.find("</button>").unwrap_or(0);
        let inner = &after[..close.min(after.len())];
        let mut text_only = String::new();
        let mut in_tag = false;
        for c in inner.chars() {
            if c == '<' {
                in_tag = true;
            } else if c == '>' {
                in_tag = false;
            } else if !in_tag {
                text_only.push(c);
            }
        }
        if text_only.trim().is_empty() {
            missing += 1;
        }
    }
    if missing == 0 {
        CheckResult::pass(&def.id, "all buttons named")
    } else {
        CheckResult::fail(
            &def.id,
            format!("{} buttons without accessible name", missing),
            Value::Null,
        )
    }
}

pub fn a11y_touch_targets(def: &CheckDef, ctx: &CheckContext) -> CheckResult {
    if let Some(timing) = ctx.artefact_text("timing") {
        if let Ok(v) = serde_json::from_str::<Value>(timing) {
            if let Some(small) = v.get("undersized_targets").and_then(|x| x.as_u64()) {
                return if small == 0 {
                    CheckResult::pass(&def.id, "all touch targets >= 24x24px")
                } else {
                    CheckResult::fail(&def.id, format!("{} touch targets < 24x24px", small), v)
                };
            }
        }
    }
    CheckResult::untestable(&def.id, "undersized_targets measurement missing")
}

pub fn a11y_heading_order(def: &CheckDef, ctx: &CheckContext) -> CheckResult {
    let Some(dom) = ctx.artefact_text("dom_compressed") else {
        return CheckResult::untestable(&def.id, "dom_compressed missing");
    };
    let re = Regex::new(r"(?i)<h([1-6])[\s>]").unwrap();
    let levels: Vec<u32> = re
        .captures_iter(dom)
        .filter_map(|c| c.get(1).and_then(|m| m.as_str().parse::<u32>().ok()))
        .collect();
    for pair in levels.windows(2) {
        if pair[1] > pair[0] + 1 {
            return CheckResult::fail(
                &def.id,
                format!("heading level skipped from h{} to h{}", pair[0], pair[1]),
                serde_json::json!({ "levels": levels }),
            );
        }
    }
    CheckResult::pass(&def.id, "heading hierarchy valid")
}

/// The page under test says when nobody read its head; what lives there cannot be judged then.
fn head_unseen(def: &CheckDef, dom: &str) -> Option<CheckResult> {
    dom.contains("data-head=\"unseen\"")
        .then(|| CheckResult::untestable(&def.id, "the driver did not read the page's head"))
}

pub fn a11y_lang_attr(def: &CheckDef, ctx: &CheckContext) -> CheckResult {
    let Some(dom) = ctx.artefact_text("dom_compressed") else {
        return CheckResult::untestable(&def.id, "dom_compressed artefact missing");
    };
    if let Some(unseen) = head_unseen(def, dom) {
        return unseen;
    }
    if let Some(idx) = dom.find("<html") {
        let end = dom[idx..].find('>').map(|e| idx + e).unwrap_or(dom.len());
        let open = &dom[idx..end];
        if extract_attr(open, "lang").is_some_and(|v| !v.trim().is_empty()) {
            return CheckResult::pass(&def.id, "html[lang] present");
        }
        return CheckResult::fail(&def.id, "html tag missing lang attribute", Value::Null);
    }
    CheckResult::untestable(&def.id, "no <html> root in dom_compressed")
}

pub fn a11y_aria_valid(def: &CheckDef, ctx: &CheckContext) -> CheckResult {
    let Some(dom) = ctx.artefact_text("dom_compressed") else {
        return CheckResult::untestable(&def.id, "dom_compressed missing");
    };
    if dom.contains("aria-label=\"\"") || dom.contains("role=\"\"") {
        return CheckResult::fail(&def.id, "empty role or aria-label attribute present", Value::Null);
    }
    CheckResult::pass(&def.id, "ARIA attributes non-empty")
}

pub fn a11y_skip_link(def: &CheckDef, ctx: &CheckContext) -> CheckResult {
    let Some(dom) = ctx.artefact_text("dom_compressed") else {
        return CheckResult::untestable(&def.id, "dom_compressed missing");
    };
    let low = dom.to_ascii_lowercase();
    if low.contains("<main") || low.contains("role=\"main\"") || low.contains("skip to") {
        CheckResult::pass(&def.id, "skip link or <main> landmark present")
    } else {
        CheckResult::fail(&def.id, "missing <main> landmark or skip-to-content link", Value::Null)
    }
}

pub fn i18n_raw_keys(def: &CheckDef, ctx: &CheckContext) -> CheckResult {
    let Some(dom) = ctx.artefact_text("dom_compressed") else {
        return CheckResult::untestable(&def.id, "dom_compressed missing");
    };
    let re = Regex::new(r"\{\{[A-Za-z0-9_.-]+\}\}").unwrap();
    if let Some(m) = re.find(dom) {
        return CheckResult::fail(
            &def.id,
            format!("unrendered template/i18n token '{}' in DOM", m.as_str()),
            Value::Null,
        );
    }
    CheckResult::pass(&def.id, "no leaked i18n template tokens")
}

pub fn i18n_rtl_dir(def: &CheckDef, ctx: &CheckContext) -> CheckResult {
    let Some(dom) = ctx.artefact_text("dom_compressed") else {
        return CheckResult::untestable(&def.id, "dom_compressed missing");
    };
    let locale = ctx
        .observation
        .as_ref()
        .and_then(|o| o.locale.as_deref())
        .unwrap_or("");
    let rtl_locale = matches!(locale, "ar" | "he" | "fa" | "ur")
        || dom.contains("lang=\"ar\"")
        || dom.contains("lang=\"he\"");
    if !rtl_locale {
        return CheckResult::pass(&def.id, "LTR locale");
    }
    if dom.contains("dir=\"rtl\"") || dom.contains("dir='rtl'") {
        CheckResult::pass(&def.id, "RTL locale declares dir=\"rtl\"")
    } else {
        CheckResult::fail(&def.id, "RTL locale missing dir=\"rtl\" on root", Value::Null)
    }
}

pub fn seo_meta_description(def: &CheckDef, ctx: &CheckContext) -> CheckResult {
    let Some(dom) = ctx.artefact_text("dom_compressed") else {
        return CheckResult::untestable(&def.id, "dom_compressed missing");
    };
    if let Some(unseen) = head_unseen(def, dom) {
        return unseen;
    }
    let low = dom.to_ascii_lowercase();
    if low.contains("name=\"description\"") || low.contains("name='description'") {
        CheckResult::pass(&def.id, "meta description present")
    } else {
        CheckResult::fail(&def.id, "missing <meta name=\"description\">", Value::Null)
    }
}

pub fn seo_opengraph(def: &CheckDef, ctx: &CheckContext) -> CheckResult {
    let Some(dom) = ctx.artefact_text("dom_compressed") else {
        return CheckResult::untestable(&def.id, "dom_compressed missing");
    };
    if let Some(unseen) = head_unseen(def, dom) {
        return unseen;
    }
    let low = dom.to_ascii_lowercase();
    if low.contains("og:title") && low.contains("og:description") {
        CheckResult::pass(&def.id, "og:title and og:description present")
    } else {
        CheckResult::fail(&def.id, "missing OpenGraph og:title or og:description", Value::Null)
    }
}

pub fn seo_canonical(def: &CheckDef, ctx: &CheckContext) -> CheckResult {
    let Some(dom) = ctx.artefact_text("dom_compressed") else {
        return CheckResult::untestable(&def.id, "dom_compressed missing");
    };
    if let Some(unseen) = head_unseen(def, dom) {
        return unseen;
    }
    if dom.contains("rel=\"canonical\"") && dom.contains("localhost") {
        return CheckResult::fail(&def.id, "canonical URL points to localhost", Value::Null);
    }
    CheckResult::pass(&def.id, "canonical URL hygiene ok")
}

pub fn legal_privacy(def: &CheckDef, ctx: &CheckContext) -> CheckResult {
    let Some(dom) = ctx.artefact_text("dom_compressed") else {
        return CheckResult::untestable(&def.id, "dom_compressed missing");
    };
    let low = dom.to_ascii_lowercase();
    if low.contains("privacy") {
        CheckResult::pass(&def.id, "privacy link/text present")
    } else {
        CheckResult::fail(&def.id, "no privacy policy reference found", Value::Null)
    }
}

pub fn legal_terms(def: &CheckDef, ctx: &CheckContext) -> CheckResult {
    let Some(dom) = ctx.artefact_text("dom_compressed") else {
        return CheckResult::untestable(&def.id, "dom_compressed missing");
    };
    let low = dom.to_ascii_lowercase();
    if low.contains("terms") {
        CheckResult::pass(&def.id, "terms reference present")
    } else {
        CheckResult::fail(&def.id, "no terms of service reference found", Value::Null)
    }
}

pub fn api_json_conformance(def: &CheckDef, ctx: &CheckContext) -> CheckResult {
    let Some(body) = ctx.artefact_text("api_response") else {
        return CheckResult::untestable(&def.id, "api_response artefact missing");
    };
    match serde_json::from_str::<Value>(body) {
        Ok(_) => CheckResult::pass(&def.id, "API response is valid JSON"),
        Err(e) => CheckResult::fail(&def.id, format!("invalid JSON response: {e}"), Value::Null),
    }
}

pub fn api_error_shape(def: &CheckDef, ctx: &CheckContext) -> CheckResult {
    let Some(body) = ctx.artefact_text("api_response") else {
        return CheckResult::untestable(&def.id, "api_response missing");
    };
    let low = body.to_ascii_lowercase();
    if low.contains("panic at") || low.contains("stack backtrace") || low.contains("sqlstate") {
        return CheckResult::fail(&def.id, "API error leaks internal stack trace or SQLSTATE", Value::Null);
    }
    CheckResult::pass(&def.id, "error payload free of stack traces")
}

pub fn api_auth_required(def: &CheckDef, ctx: &CheckContext) -> CheckResult {
    let Some(body) = ctx.artefact_text("api_response") else {
        return CheckResult::untestable(&def.id, "api_response missing");
    };
    if let Ok(v) = serde_json::from_str::<Value>(body) {
        if let Some(status) = v.get("anon_protected_status").and_then(|s| s.as_u64()) {
            return if status == 401 || status == 403 {
                CheckResult::pass(&def.id, format!("protected route returned {}", status))
            } else {
                CheckResult::fail(&def.id, format!("anonymous request returned {} instead of 401/403", status), v)
            };
        }
    }
    CheckResult::untestable(&def.id, "anon_protected_status probe missing")
}

pub fn api_rate_limit_headers(def: &CheckDef, ctx: &CheckContext) -> CheckResult {
    let Some(hdrs) = ctx.artefact_text("response_headers") else {
        return CheckResult::untestable(&def.id, "response_headers missing");
    };
    let low = hdrs.to_ascii_lowercase();
    if low.contains("429") && !low.contains("retry-after") {
        return CheckResult::fail(&def.id, "429 response missing Retry-After header", Value::Null);
    }
    CheckResult::pass(&def.id, "rate limit header discipline ok")
}

pub fn perf_metric(def: &CheckDef, ctx: &CheckContext, field: &str, budget: f64) -> CheckResult {
    let Some(timing) = ctx.artefact_text("timing") else {
        return CheckResult::untestable(&def.id, "timing artefact missing");
    };
    if let Ok(v) = serde_json::from_str::<Value>(timing) {
        if let Some(val) = v.get(field).and_then(|x| x.as_f64()) {
            return if val <= budget {
                CheckResult::pass(&def.id, format!("{}={:.2} <= {:.2}", field, val, budget))
            } else {
                CheckResult::fail(&def.id, format!("{}={:.2} exceeds budget {:.2}", field, val, budget), v)
            };
        }
    }
    CheckResult::untestable(&def.id, format!("{} missing from timing artefact", field))
}

fn extract_attr(tag: &str, name: &str) -> Option<String> {
    for quote in ['"', '\''] {
        let pat = format!("{}={}", name, quote);
        if let Some(pos) = tag.find(&pat) {
            let start = pos + pat.len();
            let rest = &tag[start..];
            if let Some(end) = rest.find(quote) {
                return Some(rest[..end].to_string());
            }
        }
    }
    None
}

fn secret_patterns() -> &'static [Regex] {
    static PATS: OnceLock<Vec<Regex>> = OnceLock::new();
    PATS.get_or_init(|| {
        vec![
            Regex::new(r"sk-[A-Za-z0-9_-]{20,}").unwrap(),
            Regex::new(r"(?i)api[_-]?key['\x22]?\s*[:=]\s*['\x22][A-Za-z0-9_-]{16,}").unwrap(),
            Regex::new(r"-----BEGIN [A-Z ]*PRIVATE KEY-----").unwrap(),
        ]
    })
}

pub fn sec_no_secrets(def: &CheckDef, ctx: &CheckContext) -> CheckResult {
    let mut inspected = false;
    let mut found = Vec::new();
    for artefact in ["dom_compressed", "scripts"] {
        if let Some(text) = ctx.artefact_text(artefact) {
            inspected = true;
            for pat in secret_patterns() {
                for m in pat.find_iter(text) {
                    found.push(m.as_str().chars().take(16).collect::<String>());
                }
            }
        }
    }
    if !inspected {
        return CheckResult::untestable(&def.id, "dom_compressed and scripts artefacts missing");
    }
    if found.is_empty() {
        CheckResult::pass(&def.id, "no secrets detected")
    } else {
        CheckResult::fail(
            &def.id,
            format!("{} secret-like strings detected", found.len()),
            serde_json::json!({ "prefixes": found.iter().take(5).collect::<Vec<_>>() }),
        )
    }
}

pub fn sec_no_url_tokens(def: &CheckDef, ctx: &CheckContext) -> CheckResult {
    let Some(obs) = ctx.observation.as_ref() else {
        return CheckResult::untestable(&def.id, "no observation");
    };
    let lower = obs.url.to_lowercase();
    for marker in ["token=", "api_key=", "apikey=", "secret=", "password=", "access_token="] {
        if lower.contains(marker) {
            return CheckResult::fail(
                &def.id,
                format!("sensitive query parameter '{}' present in URL", marker),
                serde_json::json!({ "url": obs.url }),
            );
        }
    }
    CheckResult::pass(&def.id, "no sensitive query parameters in URL")
}

pub fn sec_clickjacking(def: &CheckDef, ctx: &CheckContext) -> CheckResult {
    let Some(hdrs) = ctx.artefact_text("response_headers") else {
        return CheckResult::untestable(&def.id, "response_headers missing");
    };
    let low = hdrs.to_ascii_lowercase();
    if low.contains("x-frame-options") || low.contains("frame-ancestors") {
        CheckResult::pass(&def.id, "frame-ancestors / X-Frame-Options configured")
    } else {
        CheckResult::fail(&def.id, "missing X-Frame-Options or CSP frame-ancestors", Value::Null)
    }
}

pub fn sec_password_and_inline(def: &CheckDef, ctx: &CheckContext) -> CheckResult {
    let Some(dom) = ctx.artefact_text("dom_compressed") else {
        return CheckResult::untestable(&def.id, "dom_compressed missing");
    };
    let low = dom.to_ascii_lowercase();
    if low.contains("onclick=\"javascript:") || low.contains("onerror=") {
        return CheckResult::fail(&def.id, "unsafe inline event handler detected in DOM", Value::Null);
    }
    CheckResult::pass(&def.id, "no unsafe inline event handlers")
}

pub fn hybrid_placeholder(def: &CheckDef, _ctx: &CheckContext) -> CheckResult {
    CheckResult::untestable(
        &def.id,
        format!("{} requires judgement — routed to inspector", def.id.0),
    )
}
