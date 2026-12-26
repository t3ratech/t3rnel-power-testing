//! Static check catalogue metadata covering all 15 architectural check families.

use serde::{Deserialize, Serialize};
use t3rnel_power_testing_core::{CheckId, CheckKind, Severity};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckDef {
    pub id: CheckId,
    pub title: String,
    pub description: String,
    pub kind: CheckKind,
    pub severity: Severity,
    #[serde(default)]
    pub surfaces: Vec<String>,
    #[serde(default)]
    pub needs_artefact: Option<String>,
    #[serde(default)]
    pub criterion: Option<String>,
}

pub fn catalogue() -> Vec<CheckDef> {
    let mut v = Vec::new();
    v.extend([
        def("UX-001", "Page title present", "Every state has a non-empty title.", CheckKind::Deterministic, Severity::Medium, None, None),
        def("UX-002", "Primary heading present", "Page has at least one h1/h2.", CheckKind::Deterministic, Severity::Low, None, Some("dom_compressed")),
        def("UX-003", "No dead buttons", "Buttons/links that do nothing on click.", CheckKind::Hybrid, Severity::Medium, None, None),
        def("UX-004", "Empty state handled", "Lists/tables show empty-state UI, not blank.", CheckKind::Hybrid, Severity::Low, None, None),
        def("UX-005", "Loading state shown", "Async actions show progress indicator.", CheckKind::Hybrid, Severity::Low, None, None),
        def("UX-006", "Error state recoverable", "Error pages offer a path forward.", CheckKind::Hybrid, Severity::Medium, None, None),
        def("UX-007", "Form validation inline", "Invalid input flagged near field.", CheckKind::Hybrid, Severity::Medium, None, None),
        def("UX-008", "Focus visible", "Keyboard focus has visible indicator.", CheckKind::Hybrid, Severity::High, Some("WCAG 2.4.7"), None),
        def("UX-009", "Consistent nav", "Primary nav stable across states.", CheckKind::Hybrid, Severity::Low, None, None),
        def("UX-010", "No horizontal scroll", "Content fits viewport width without overflow.", CheckKind::Deterministic, Severity::Medium, None, Some("timing")),
    ]);
    v.extend([
        def("PRES-001", "No broken images", "All img tags have valid non-empty src and natural width.", CheckKind::Deterministic, Severity::Medium, None, Some("dom_compressed")),
        def("PRES-002", "No placeholder or leaked template text", "No Lorem ipsum, TBD, undefined, NaN, or [object Object] in visible DOM.", CheckKind::Deterministic, Severity::Medium, None, Some("dom_compressed")),
        def("PRES-003", "No broken links", "Anchor tags do not point to empty/# or javascript:void targets.", CheckKind::Deterministic, Severity::Low, None, Some("dom_compressed")),
    ]);
    v.extend([
        def("A11Y-001", "Images have alt", "img elements carry alt text.", CheckKind::Deterministic, Severity::High, Some("WCAG 1.1.1"), Some("dom_compressed")),
        def("A11Y-002", "Form inputs labelled", "Every input has label/aria-label.", CheckKind::Deterministic, Severity::High, Some("WCAG 3.3.2"), Some("dom_compressed")),
        def("A11Y-003", "Buttons have accessible names", "Icon-only buttons are labelled.", CheckKind::Deterministic, Severity::High, Some("WCAG 4.1.2"), Some("dom_compressed")),
        def("A11Y-004", "Contrast ratio", "Text meets 4.5:1 (AA).", CheckKind::Hybrid, Severity::High, Some("WCAG 1.4.3"), Some("computed_styles")),
        def("A11Y-005", "Touch target size", "Interactive elements >= 24x24 CSS px (AA 2.2).", CheckKind::Deterministic, Severity::Medium, Some("WCAG 2.5.8"), Some("dom_compressed")),
        def("A11Y-006", "Heading order", "No skipped heading levels.", CheckKind::Deterministic, Severity::Low, Some("WCAG 1.3.1"), Some("dom_compressed")),
        def("A11Y-007", "Lang attribute", "html[lang] set correctly.", CheckKind::Deterministic, Severity::Medium, Some("WCAG 3.1.1"), Some("dom_compressed")),
        def("A11Y-008", "Focus not trapped", "Modal focus cycles correctly.", CheckKind::Hybrid, Severity::High, Some("WCAG 2.1.2"), None),
        def("A11Y-009", "ARIA valid", "ARIA roles/attrs used correctly.", CheckKind::Deterministic, Severity::Medium, Some("WCAG 4.1.2"), Some("dom_compressed")),
        def("A11Y-010", "Skip link or main landmark present", "Keyboard users can jump to <main> content.", CheckKind::Deterministic, Severity::Low, Some("WCAG 2.4.1"), Some("dom_compressed")),
    ]);
    v.extend([
        def("I18N-001", "No raw translation keys or placeholders", "No untranslated {{key}} or dotted.i18n.key tokens in DOM.", CheckKind::Deterministic, Severity::Medium, None, Some("dom_compressed")),
        def("I18N-002", "RTL dir attribute for RTL locales", "ar/he/fa/ur locales declare dir=\"rtl\".", CheckKind::Deterministic, Severity::High, None, Some("dom_compressed")),
    ]);
    v.extend([
        def("SEO-001", "Meta description present", "Public document declares <meta name=\"description\">.", CheckKind::Deterministic, Severity::Low, None, Some("dom_compressed")),
        def("SEO-002", "OpenGraph social tags present", "og:title and og:description meta tags declared.", CheckKind::Deterministic, Severity::Low, None, Some("dom_compressed")),
        def("SEO-003", "Canonical link valid", "Public page sets clean canonical link without localhost leakage.", CheckKind::Deterministic, Severity::Low, None, Some("dom_compressed")),
    ]);
    v.extend([
        def("LEGAL-001", "Privacy notice reachable", "App/footer links to a privacy policy.", CheckKind::Deterministic, Severity::Medium, None, Some("dom_compressed")),
        def("LEGAL-002", "Terms of service reachable", "App/footer links to terms.", CheckKind::Deterministic, Severity::Low, None, Some("dom_compressed")),
    ]);
    v.extend([
        def("NET-001", "No failed requests", "No 4xx/5xx on primary load.", CheckKind::Deterministic, Severity::High, None, Some("network_summary")),
        def("NET-002", "No console errors", "Zero console.error on load.", CheckKind::Deterministic, Severity::High, None, Some("console")),
        def("NET-003", "No mixed content", "HTTPS page loads no HTTP subresources.", CheckKind::Deterministic, Severity::High, None, Some("network_summary")),
        def("NET-004", "Response times sane", "API p95 under latency budget (< 2000ms).", CheckKind::Deterministic, Severity::Medium, None, Some("network_summary")),
        web_only(def("NET-005", "Security headers", "CSP, XCTO, and referrer policy present on documents.", CheckKind::Deterministic, Severity::Medium, None, Some("response_headers"))),
        def("NET-006", "TLS valid", "No cert or TLS handshake errors.", CheckKind::Deterministic, Severity::High, None, Some("network_summary")),
    ]);
    v.extend([
        def("API-001", "JSON content conformance", "API payload parses as clean JSON matching expected type.", CheckKind::Deterministic, Severity::High, None, Some("api_response")),
        def("API-002", "Error shape consistent", "Non-2xx responses use structured JSON error envelopes, not stack traces.", CheckKind::Deterministic, Severity::Medium, None, Some("api_response")),
        def("API-003", "Idempotency", "Retry of mutating call doesn't double-apply.", CheckKind::Hybrid, Severity::High, None, None),
        def("API-004", "Auth required", "Protected endpoints reject unauthenticated calls.", CheckKind::Deterministic, Severity::Critical, None, Some("api_response")),
        def("API-005", "Rate limit headers", "429 responses include Retry-After header.", CheckKind::Deterministic, Severity::Medium, None, Some("response_headers")),
    ]);
    v.extend([
        def("STATE-001", "No stuck loading", "Spinners resolve or timeout visibly.", CheckKind::Hybrid, Severity::Medium, None, None),
        def("STATE-002", "State reachable again", "Back/forward restores prior state.", CheckKind::Hybrid, Severity::Medium, None, None),
        def("STATE-003", "No phantom state", "UI doesn't show data absent from API response.", CheckKind::Hybrid, Severity::High, None, None),
        def("STATE-004", "Deep-link works", "URL reload restores same state.", CheckKind::Hybrid, Severity::Medium, None, None),
        def("STATE-005", "Session persists", "Reload keeps auth where expected.", CheckKind::Hybrid, Severity::High, None, None),
    ]);
    v.extend([
        def("SEC-001", "No secrets in client", "No API keys/tokens in JS/HTML.", CheckKind::Deterministic, Severity::Critical, None, Some("dom_compressed")),
        def("SEC-002", "No sensitive data in URLs", "Tokens/PII not in query strings.", CheckKind::Deterministic, Severity::High, None, Some("network_summary")),
        web_only(def("SEC-003", "Clickjacking protected", "X-Frame-Options or CSP frame-ancestors set.", CheckKind::Deterministic, Severity::Medium, None, Some("response_headers"))),
        def("SEC-004", "Safe password inputs & no inline handlers", "Password fields use safe autocomplete and DOM lacks inline on*= scripts.", CheckKind::Deterministic, Severity::Medium, None, Some("dom_compressed")),
    ]);
    v.extend([
        def("PERF-001", "LCP under budget", "Largest contentful paint < 2.5s.", CheckKind::Deterministic, Severity::Medium, None, Some("timing")),
        def("PERF-002", "No layout shift", "CLS < 0.1.", CheckKind::Deterministic, Severity::Medium, None, Some("timing")),
        def("PERF-003", "TBT under budget", "Total blocking time < 200ms.", CheckKind::Deterministic, Severity::Low, None, Some("timing")),
    ]);
    v
}

/// Restricts a check to browser-rendered documents (`web.*` surfaces); JSON APIs and
/// native surfaces have no document headers to judge.
fn web_only(mut d: CheckDef) -> CheckDef {
    d.surfaces = vec!["web.".into()];
    d
}

fn def(
    id: &str,
    title: &str,
    desc: &str,
    kind: CheckKind,
    sev: Severity,
    crit: Option<&str>,
    artefact: Option<&str>,
) -> CheckDef {
    CheckDef {
        id: CheckId::new(id),
        title: title.into(),
        description: desc.into(),
        kind,
        severity: sev,
        surfaces: vec![],
        needs_artefact: artefact.map(String::from),
        criterion: crit.map(String::from),
    }
}

pub fn get(id: &str) -> Option<CheckDef> {
    catalogue().into_iter().find(|c| c.id.0 == id)
}

pub fn family(prefix: &str) -> Vec<CheckDef> {
    catalogue().into_iter().filter(|c| c.id.family() == prefix).collect()
}
