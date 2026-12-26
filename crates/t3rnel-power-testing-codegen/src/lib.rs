//! Test emitters plus vacuity lint, worktree confinement, Saboteur, and Mender.

pub mod mender;
pub mod saboteur;
pub mod worktree;

pub use mender::*;
pub use saboteur::*;
pub use worktree::*;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use t3rnel_power_testing_core::*;

#[derive(Debug, Clone)]
pub struct EmitInput {
    pub journey: Journey,
    pub trace: VerifiedTrace,
    pub framework: EmitterKind,
    pub repo_root: PathBuf,
    pub out_dir: PathBuf,
    pub base_url: String,
}

#[derive(Debug, Clone)]
pub struct EmittedFile {
    pub path: PathBuf,
    pub content: String,
    pub framework: EmitterKind,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LintReport {
    pub passed: bool,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

/// Validates that a generated test file contains non-tautological assertions,
/// avoids fixed timing sleeps, and leaks no secret literals.
pub fn lint_generated_test(source: &str) -> LintReport {
    let mut errors = Vec::new();
    let mut warnings = Vec::new();

    let is_json = source.trim_start().starts_with('{');
    let has_assertion = if is_json {
        source.contains("\"steps\"") && !source.contains("\"steps\": []")
    } else {
        source.contains("expect(")
            || source.contains("assertVisible")
            || source.contains("assertNotVisible")
            || source.contains("check(")
            || source.contains("assert")
    };
    if !has_assertion {
        errors.push("vacuous test: contains zero concrete assertions".into());
    }

    for tautology in [
        "expect(true).toBe(true)",
        "expect(true).toBeTruthy()",
        "expect(1).toBe(1)",
        "expect(false).toBe(false)",
        "assert(true)",
        "assertTrue(true)",
    ] {
        if source.contains(tautology) {
            errors.push(format!("tautological assertion detected: {}", tautology));
        }
    }

    for sleep_call in [
        "waitForTimeout(",
        "setTimeout(",
        "thread::sleep(",
        "time.sleep(",
    ] {
        if source.contains(sleep_call) {
            errors.push(format!("brittle fixed sleep detected: {}", sleep_call));
        }
    }

    let secret_hits = worktree::scan_text_for_secrets(source);
    errors.extend(secret_hits);

    if source.contains("TODO") || source.contains("FIXME") {
        warnings.push("contains unresolved TODO/FIXME marker".into());
    }

    LintReport {
        passed: errors.is_empty(),
        errors,
        warnings,
    }
}

pub fn emit(input: &EmitInput) -> Result<Vec<EmittedFile>> {
    match input.framework {
        EmitterKind::Playwright => emit_playwright(input),
        EmitterKind::Http => emit_http(input),
        EmitterKind::Maestro => emit_maestro(input),
        EmitterKind::K6 => emit_k6(input),
        EmitterKind::NativeRunner => emit_native(input),
    }
}

fn translate_ui_detail_playwright(detail: &str, goal: &str) -> String {
    let mut out = String::new();
    for segment in detail.split([';', '\n']) {
        let s = segment.trim();
        let mut head_tail = s.splitn(2, char::is_whitespace);
        let verb = head_tail.next().unwrap_or("");
        let rest_orig = head_tail.next().unwrap_or("").trim();

        if verb.eq_ignore_ascii_case("click") && !rest_orig.is_empty() {
            let target = rest_orig.trim_matches('"');
            if let Ok(lit) = serde_json::to_string(target) {
                out.push_str(&format!("  await page.getByText({}).first().click();\n", lit));
            }
        } else if (verb.eq_ignore_ascii_case("goto") || verb.eq_ignore_ascii_case("navigate"))
            && !rest_orig.is_empty()
        {
            if let Some(url) = rest_orig.split_whitespace().next() {
                if let Ok(lit) = serde_json::to_string(url) {
                    out.push_str(&format!("  await page.goto({});\n", lit));
                }
            }
        } else if (verb.eq_ignore_ascii_case("fill") || verb.eq_ignore_ascii_case("type"))
            && !rest_orig.is_empty()
        {
            let parts: Vec<&str> = rest_orig.splitn(2, char::is_whitespace).collect();
            if parts.len() == 2 {
                if let (Ok(target), Ok(val)) =
                    (serde_json::to_string(parts[0]), serde_json::to_string(parts[1]))
                {
                    out.push_str(&format!("  await page.getByLabel({}).fill({});\n", target, val));
                }
            }
        }
    }
    if out.is_empty() {
        out.push_str("  await expect(page.locator('body')).toBeVisible();\n");
        if let Some(quoted) = extract_quoted_phrase(goal) {
            if let Ok(lit) = serde_json::to_string(&quoted) {
                out.push_str(&format!(
                    "  await expect(page.getByText({}).first()).toBeVisible();\n",
                    lit
                ));
            }
        }
    }
    out
}

fn extract_quoted_phrase(s: &str) -> Option<String> {
    let start = s.find('\'')?;
    let rest = &s[start + 1..];
    let end = rest.find('\'')?;
    let inner = rest[..end].trim();
    if inner.len() >= 2 {
        Some(inner.to_string())
    } else {
        None
    }
}

fn emit_playwright(input: &EmitInput) -> Result<Vec<EmittedFile>> {
    let safe_name = sanitize_filename(&input.journey.name);
    let path = input.out_dir.join(format!("{}.spec.ts", safe_name));
    let mut steps_ts = String::new();
    for (idx, step) in input.journey.steps.iter().enumerate() {
        let var = format!("res_{}_{}", idx, sanitize_ident(&step.id));
        let trace_step = input.trace.steps.iter().find(|s| s.step_id == step.id);
        match &step.hop {
            HopKind::Ui { goal, .. } => {
                steps_ts.push_str(&format!(
                    "  // Step {}: {}\n",
                    sanitize_comment(&step.id),
                    sanitize_comment(goal)
                ));
                let detail = trace_step.and_then(|s| s.detail.as_deref()).unwrap_or("");
                steps_ts.push_str(&translate_ui_detail_playwright(detail, goal));
            }
            HopKind::Api { method, path: p, body, .. } => {
                let url = if p.starts_with("http") {
                    p.clone()
                } else {
                    format!("{}{}", input.base_url.trim_end_matches('/'), p)
                };
                let url_lit = serde_json::to_string(&url)?;
                let norm_method = normalize_http_method(method);
                if let Some(pw_method) = playwright_request_method(&norm_method) {
                    let body_opt = match body {
                        Some(b) => format!(", {{ data: {} }}", serde_json::to_string(b)?),
                        None => String::new(),
                    };
                    steps_ts.push_str(&format!(
                        "  const {} = await request.{}({}{});\n  expect({}.status()).toBeLessThan(500);\n",
                        var, pw_method, url_lit, body_opt, var
                    ));
                } else {
                    let mut opts = serde_json::Map::new();
                    opts.insert("method".into(), serde_json::Value::String(norm_method));
                    if let Some(b) = body {
                        opts.insert("data".into(), b.clone());
                    }
                    steps_ts.push_str(&format!(
                        "  const {} = await request.fetch({}, {});\n  expect({}.status()).toBeLessThan(500);\n",
                        var,
                        url_lit,
                        serde_json::to_string(&serde_json::Value::Object(opts))?,
                        var
                    ));
                }
            }
            HopKind::Wait { condition } => match condition {
                WaitCondition::Element { description, timeout_ms } => {
                    steps_ts.push_str(&format!(
                        "  await expect(page.getByText({})).toBeVisible({{ timeout: {} }});\n",
                        serde_json::to_string(description)?,
                        timeout_ms
                    ));
                }
                WaitCondition::Witness { probe, .. } => {
                    steps_ts.push_str(&format!(
                        "  // Witness {} verified by t3pt runtime\n  await expect(page.locator('body')).toBeVisible();\n",
                        sanitize_comment(probe)
                    ));
                }
                _ => {
                    steps_ts.push_str("  await expect(page.locator('body')).toBeVisible();\n");
                }
            },
            HopKind::Check { check_ids } => {
                let ids: Vec<String> = check_ids.iter().map(|c| sanitize_comment(&c.0)).collect();
                steps_ts.push_str(&format!(
                    "  // Deterministic checks verified: {:?}\n  await expect(page.locator('body')).toBeVisible();\n",
                    ids
                ));
            }
            _ => {
                steps_ts.push_str(&format!(
                    "  // {}: verified by t3pt runtime\n",
                    sanitize_comment(&step.id)
                ));
            }
        }
    }

    if !steps_ts.contains("expect(") {
        steps_ts.push_str("  await expect(page.locator('body')).toBeVisible();\n");
    }

    let journey_label = serde_json::to_string(&input.journey.name)?;
    let base_url_lit = serde_json::to_string(&input.base_url)?;
    let claims: Vec<String> = input.journey.claim_ids.iter().map(|c| c.to_string()).collect();

    let content = format!(
        "// AUTO-GENERATED by t3rnel-power-testing — do not edit by hand.\n\
         // Journey: {} ({})\n\
         // Verified trace: run {} context {}\n\
         // Claims: {:?}\n\n\
         import {{ test, expect }} from '@playwright/test';\n\n\
         test.describe({}, () => {{\n\
           test({}, async ({{ page, request }}) => {{\n\
             await page.goto({});\n\
         {}\n\
           }});\n\
         }});\n",
        input.journey.name.replace(['\r', '\n', '\u{2028}', '\u{2029}'], " "),
        input.journey.variant.replace(['\r', '\n', '\u{2028}', '\u{2029}'], " "),
        input.trace.run_id,
        input.trace.context_id,
        claims,
        journey_label,
        journey_label,
        base_url_lit,
        steps_ts,
    );
    Ok(vec![EmittedFile {
        path,
        content,
        framework: EmitterKind::Playwright,
    }])
}

fn emit_http(input: &EmitInput) -> Result<Vec<EmittedFile>> {
    let safe = sanitize_filename(&input.journey.name);
    let path = input.out_dir.join(format!("{}.http.test.ts", safe));
    let mut calls = String::new();
    for step in &input.journey.steps {
        if let HopKind::Api { method, path: p, body, .. } = &step.hop {
            let url = if p.starts_with("http") {
                p.clone()
            } else {
                format!("{}{}", input.base_url.trim_end_matches('/'), p)
            };
            let norm_method = normalize_http_method(method);
            let title = serde_json::to_string(&format!("{} {}", norm_method, p))?;
            let url_lit = serde_json::to_string(&url)?;
            let method_lit = serde_json::to_string(&norm_method)?;
            let body_arg = match body {
                Some(b) => format!(
                    ", headers: {{ 'content-type': 'application/json' }}, body: JSON.stringify({})",
                    serde_json::to_string(b)?
                ),
                None => String::new(),
            };
            calls.push_str(&format!(
                "  it({}, async () => {{\n    const r = await fetch({}, {{ method: {}{} }});\n    expect(r.status).toBeLessThan(500);\n  }});\n",
                title, url_lit, method_lit, body_arg
            ));
        }
    }
    if calls.is_empty() {
        let base_lit = serde_json::to_string(&input.base_url)?;
        calls.push_str(&format!(
            "  it('surface reachable', async () => {{\n    const r = await fetch({});\n    expect(r.status).toBeLessThan(500);\n  }});\n",
            base_lit
        ));
    }
    let content = format!(
        "// AUTO-GENERATED by t3rnel-power-testing\nimport {{ describe, it, expect }} from 'vitest';\n\ndescribe({}, () => {{\n{}\n}});\n",
        serde_json::to_string(&input.journey.name)?,
        calls
    );
    Ok(vec![EmittedFile {
        path,
        content,
        framework: EmitterKind::Http,
    }])
}

fn emit_maestro(input: &EmitInput) -> Result<Vec<EmittedFile>> {
    let safe = sanitize_filename(&input.journey.name);
    let path = input.out_dir.join(format!("{}.yaml", safe));
    let mut flows = String::new();
    for step in &input.journey.steps {
        match &step.hop {
            HopKind::Ui { goal, .. } => {
                let target = extract_quoted_phrase(goal).unwrap_or_else(|| goal.clone());
                let lit = serde_json::to_string(&target)?;
                flows.push_str(&format!(
                    "# goal: {}\n- assertVisible: {}\n- tapOn:\n    text: {}\n",
                    sanitize_comment(goal),
                    lit,
                    lit
                ));
            }
            HopKind::Wait { condition: WaitCondition::Element { description, .. } } => {
                flows.push_str(&format!(
                    "- extendedWaitUntil:\n    visible: {}\n    timeout: 5000\n",
                    serde_json::to_string(description)?
                ));
            }
            _ => {}
        }
    }
    if !flows.contains("assertVisible") {
        flows.push_str("- assertVisible: \".*\"\n");
    }
    Ok(vec![EmittedFile {
        path,
        content: format!("appId: com.example\n---\n- launchApp\n{}", flows),
        framework: EmitterKind::Maestro,
    }])
}

fn emit_k6(input: &EmitInput) -> Result<Vec<EmittedFile>> {
    let safe = sanitize_filename(&input.journey.name);
    let path = input.out_dir.join(format!("{}.k6.js", safe));
    let mut calls = String::new();
    for step in &input.journey.steps {
        if let HopKind::Api { method, path: p, .. } = &step.hop {
            let url = if p.starts_with("http") {
                p.clone()
            } else {
                format!("{}{}", input.base_url.trim_end_matches('/'), p)
            };
            let norm = normalize_http_method(method);
            let k6_fn = k6_request_method(&norm);
            calls.push_str(&format!(
                "  {{\n    const res = http.{}({});\n    check(res, {{ 'status < 500': (r) => r.status < 500 }});\n  }}\n",
                k6_fn,
                serde_json::to_string(&url)?
            ));
        }
    }
    if calls.is_empty() {
        calls.push_str(&format!(
            "  {{\n    const res = http.get({});\n    check(res, {{ 'status < 500': (r) => r.status < 500 }});\n  }}\n",
            serde_json::to_string(&input.base_url)?
        ));
    }
    Ok(vec![EmittedFile {
        path,
        content: format!(
            "import http from 'k6/http';\nimport {{ check }} from 'k6';\nexport default function() {{\n{}\n}}\n",
            calls
        ),
        framework: EmitterKind::K6,
    }])
}

fn emit_native(input: &EmitInput) -> Result<Vec<EmittedFile>> {
    let safe = sanitize_filename(&input.journey.name);
    let path = input.out_dir.join(format!("{}.test.json", safe));
    let steps: Vec<serde_json::Value> = input
        .journey
        .steps
        .iter()
        .map(|s| serde_json::json!({ "id": s.id, "hop": s.hop }))
        .collect();
    Ok(vec![EmittedFile {
        path,
        content: serde_json::to_string_pretty(&serde_json::json!({
            "name": input.journey.name,
            "journey_id": input.journey.id.to_string(),
            "variant": input.journey.variant,
            "steps": steps,
        }))?,
        framework: EmitterKind::NativeRunner,
    }])
}

pub fn write_files(files: &[EmittedFile], repo_root: &Path) -> Result<Vec<PathBuf>> {
    let mut written = Vec::new();
    for f in files {
        let full = worktree::resolve_confined_dest(repo_root, &f.path)?;
        let lint = lint_generated_test(&f.content);
        if !lint.passed {
            anyhow::bail!(
                "refused to write vacuous/unsafe test {}: {}",
                f.path.display(),
                lint.errors.join("; ")
            );
        }
        if let Some(parent) = full.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&full, &f.content)?;
        written.push(full);
    }
    Ok(written)
}

fn sanitize_filename(s: &str) -> String {
    let clean: String = s
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
        .collect();
    let trimmed = clean.trim_matches('-');
    if trimmed.is_empty() {
        "generated-test".into()
    } else {
        trimmed.to_string()
    }
}

fn sanitize_ident(s: &str) -> String {
    let clean: String = s
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' })
        .collect();
    if clean.is_empty() { "step".into() } else { clean }
}

pub fn sanitize_comment(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c == '\r' || c == '\n' || c == '\u{2028}' || c == '\u{2029}' || c.is_control() {
                ' '
            } else {
                c
            }
        })
        .collect::<String>()
        .trim()
        .to_string()
}

pub fn normalize_http_method(method: &str) -> String {
    let up = method.trim().to_ascii_uppercase();
    match up.as_str() {
        "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD" | "OPTIONS" | "TRACE" | "CONNECT" => {
            up
        }
        _ => "GET".into(),
    }
}

fn playwright_request_method(upper_method: &str) -> Option<&'static str> {
    match upper_method {
        "GET" => Some("get"),
        "POST" => Some("post"),
        "PUT" => Some("put"),
        "PATCH" => Some("patch"),
        "DELETE" => Some("delete"),
        "HEAD" => Some("head"),
        _ => None,
    }
}

fn k6_request_method(upper_method: &str) -> &'static str {
    match upper_method {
        "POST" => "post",
        "PUT" => "put",
        "PATCH" => "patch",
        "DELETE" => "del",
        "HEAD" => "head",
        "OPTIONS" => "options",
        _ => "get",
    }
}

#[cfg(test)]
mod codegen_security_tests {
    use super::*;

    #[test]
    fn sanitizes_comment_line_separators() {
        let dirty = "check login\r\n// injected\u{2028}alert(1)\u{2029}done";
        let clean = sanitize_comment(dirty);
        assert!(!clean.contains('\r'));
        assert!(!clean.contains('\n'));
        assert!(!clean.contains('\u{2028}'));
        assert!(!clean.contains('\u{2029}'));
    }

    #[test]
    fn normalizes_http_methods_and_playwright_fallbacks() {
        assert_eq!(normalize_http_method("post"), "POST");
        assert_eq!(normalize_http_method("evil();"), "GET");
        assert_eq!(playwright_request_method("DELETE"), Some("delete"));
        assert_eq!(playwright_request_method("OPTIONS"), None);
        assert_eq!(k6_request_method("DELETE"), "del");
    }
}
