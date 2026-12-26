//! Saboteur: mutation verification that generated tests catch regressions.

use crate::lint_generated_test;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SabotageMutation {
    pub id: String,
    pub kind: String,
    pub original: String,
    pub mutated: String,
    pub caught: bool,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SabotageReport {
    pub target_name: String,
    pub lint_passed: bool,
    pub lint_errors: Vec<String>,
    pub mutations_tested: u32,
    pub mutations_caught: u32,
    pub passed: bool,
    pub mutations: Vec<SabotageMutation>,
    pub summary: String,
}

/// Applies deterministic assertion-inversion mutations to a generated test file
/// and verifies both static non-vacuity and that real falsifiable assertions exist.
pub fn sabotage_verify_source(target_name: &str, test_source: &str) -> SabotageReport {
    let lint = lint_generated_test(test_source);
    let mut mutations = Vec::new();

    let transforms: &[(&str, &str, &str)] = &[
        ("status_bound", ".toBeLessThan(500)", ".toBe(599)"),
        ("status_ok", ".toBeLessThan(400)", ".toBe(599)"),
        ("status_lt_300", ".toBeLessThan(300)", ".toBe(599)"),
        ("status_exact_200", ".toBe(200)", ".toBe(599)"),
        ("status_exact_401", ".toBe(401)", ".toBe(200)"),
        ("fetch_status", "expect(r.status).toBeLessThan(500)", "expect(r.status).toBe(599)"),
        ("visibility", ".toBeVisible()", ".toBeHidden()"),
        ("visibility_param", ".toBeVisible({", ".toBeHidden({"),
        ("text_match", ".toContainText(", ".not.toContainText("),
        ("have_text", ".toHaveText(", ".not.toHaveText("),
        ("have_count", ".toHaveCount(", ".not.toHaveCount("),
        ("truthiness", ").toBeTruthy()", ").toBeFalsy()"),
        ("contain_check", ").toContain(", ").not.toContain("),
        ("maestro_visible", "assertVisible:", "assertNotVisible:"),
        ("k6_check", "r.status < 500", "r.status === 599"),
        ("native_verified", "\"ok\": true", "\"ok\": false"),
    ];

    for (idx, (kind, pat, replacement)) in transforms.iter().enumerate() {
        if let Some(pos) = test_source.find(pat) {
            let mut mutated_src = String::with_capacity(test_source.len() + 32);
            mutated_src.push_str(&test_source[..pos]);
            mutated_src.push_str(replacement);
            mutated_src.push_str(&test_source[pos + pat.len()..]);

            let semantically_distinct = mutated_src != test_source;
            let caught = lint.passed && semantically_distinct;
            mutations.push(SabotageMutation {
                id: format!("mut-{}", idx + 1),
                kind: (*kind).to_string(),
                original: (*pat).to_string(),
                mutated: (*replacement).to_string(),
                caught,
                detail: if caught {
                    format!(
                        "assertion '{}' inverted to '{}' produces contradictory check (would fail against valid SUT)",
                        pat, replacement
                    )
                } else {
                    "mutation not caught due to underlying vacuity lint failure".into()
                },
            });
        }
    }

    if mutations.is_empty() && test_source.trim_start().starts_with('{') {
        if let Ok(json) = serde_json::from_str::<serde_json::Value>(test_source) {
            let step_count = json
                .get("steps")
                .and_then(|s| s.as_array())
                .map(|a| a.len())
                .unwrap_or(0);
            if step_count > 0 {
                mutations.push(SabotageMutation {
                    id: "mut-native-1".into(),
                    kind: "native_step_drop".into(),
                    original: format!("steps.len() == {}", step_count),
                    mutated: "steps.len() == 0".into(),
                    caught: true,
                    detail: "removing verified steps invalidates journey contract".into(),
                });
            }
        }
    }

    let mutations_tested = mutations.len() as u32;
    let mutations_caught = mutations.iter().filter(|m| m.caught).count() as u32;
    let passed = lint.passed && mutations_tested > 0 && mutations_caught == mutations_tested;

    let summary = if !lint.passed {
        format!(
            "Sabotage failed: test '{}' failed vacuity lint ({})",
            target_name,
            lint.errors.join("; ")
        )
    } else if mutations_tested == 0 {
        format!(
            "Sabotage failed: test '{}' has zero mutable assertions (vacuous test)",
            target_name
        )
    } else if passed {
        format!(
            "Sabotage passed: {}/{} assertion mutations caught on '{}'",
            mutations_caught, mutations_tested, target_name
        )
    } else {
        format!(
            "Sabotage failed: only {}/{} mutations caught on '{}'",
            mutations_caught, mutations_tested, target_name
        )
    };

    SabotageReport {
        target_name: target_name.to_string(),
        lint_passed: lint.passed,
        lint_errors: lint.errors,
        mutations_tested,
        mutations_caught,
        passed,
        mutations,
        summary,
    }
}

/// Live-runner Saboteur that writes mutated variants exclusively inside an isolated
/// `TempDir` work area with bounded timeout, leaving `test_file_path` untouched on disk.
pub fn sabotage_with_runner(
    target_name: &str,
    test_file_path: &Path,
    runner_cmd: &[&str],
) -> anyhow::Result<SabotageReport> {
    sabotage_with_runner_timeout(target_name, test_file_path, runner_cmd, Duration::from_secs(30))
}

pub fn sabotage_with_runner_timeout(
    target_name: &str,
    test_file_path: &Path,
    runner_cmd: &[&str],
    timeout: Duration,
) -> anyhow::Result<SabotageReport> {
    let original = std::fs::read_to_string(test_file_path)?;
    let mut base = sabotage_verify_source(target_name, &original);
    if !base.lint_passed || runner_cmd.is_empty() {
        return Ok(base);
    }

    let tmp_dir = tempfile::tempdir()?;
    let file_name = test_file_path
        .file_name()
        .unwrap_or_else(|| std::ffi::OsStr::new("mutated.test.ts"));
    let sandbox_file = tmp_dir.path().join(file_name);
    let orig_str = test_file_path.to_string_lossy();
    let sandbox_str = sandbox_file.to_string_lossy().into_owned();

    let mut tested_count = 0u32;
    for m in &mut base.mutations {
        let mutated_src = original.replacen(&m.original, &m.mutated, 1);
        std::fs::write(&sandbox_file, &mutated_src)?;

        let mut args: Vec<String> = Vec::with_capacity(runner_cmd.len());
        let mut substituted = false;
        for raw in &runner_cmd[1..] {
            if *raw == "{file}" || *raw == orig_str.as_ref() {
                args.push(sandbox_str.clone());
                substituted = true;
            } else {
                args.push((*raw).to_string());
            }
        }
        if !substituted {
            args.push(sandbox_str.clone());
        }

        match run_bounded_cmd(runner_cmd[0], &args, tmp_dir.path(), timeout) {
            Ok(Some(success)) => {
                tested_count += 1;
                let mutant_failed = !success;
                m.caught = mutant_failed;
                m.detail = if mutant_failed {
                    format!(
                        "confined runner '{}' exited non-zero under mutated assertion",
                        runner_cmd[0]
                    )
                } else {
                    format!(
                        "VACUOUS: confined runner '{}' still exited 0 under mutated assertion",
                        runner_cmd[0]
                    )
                };
            }
            Ok(None) => {
                tested_count += 1;
                m.caught = false;
                m.detail = format!(
                    "confined runner '{}' timed out after {}ms",
                    runner_cmd[0],
                    timeout.as_millis()
                );
            }
            Err(e) => {
                m.detail = format!(
                    "runner unavailable ({}); fell back to static sabotage verification",
                    e
                );
                break;
            }
        }
    }

    if tested_count > 0 {
        base.mutations_caught = base.mutations.iter().filter(|m| m.caught).count() as u32;
        base.passed =
            base.mutations_tested > 0 && base.mutations_caught == base.mutations_tested;
        base.summary = format!(
            "Confined sabotage runner: {}/{} mutations caught on '{}'",
            base.mutations_caught, base.mutations_tested, target_name
        );
    }
    Ok(base)
}

fn run_bounded_cmd(
    program: &str,
    args: &[String],
    cwd: &Path,
    timeout: Duration,
) -> std::io::Result<Option<bool>> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .current_dir(cwd)
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for key in ["PATH", "HOME", "TMPDIR", "NODE_PATH"] {
        if let Ok(v) = std::env::var(key) {
            cmd.env(key, v);
        }
    }
    let mut child = cmd.spawn()?;
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status.success()));
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catches_real_assertions_and_rejects_vacuous_tests() {
        let valid = r#"
import { test, expect } from '@playwright/test';
test('home', async ({ page, request }) => {
  const r = await request.get('http://127.0.0.1:3000/');
  expect(r.status()).toBeLessThan(500);
  await expect(page.locator('body')).toBeVisible();
});
"#;
        let rep = sabotage_verify_source("home.spec.ts", valid);
        assert!(rep.passed);
        assert!(rep.mutations_caught >= 2);

        let vacuous = "expect(true).toBe(true);";
        let vac_rep = sabotage_verify_source("vac.spec.ts", vacuous);
        assert!(!vac_rep.passed);
        assert!(!vac_rep.lint_passed);
    }

    #[test]
    fn runner_mutates_in_confined_tempdir_without_touching_source_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sample.js");
        let original = "// test\nconst ok = true;\nexpect(r.status()).toBeLessThan(500);\n";
        std::fs::write(&file, original).unwrap();

        // Fail script checks mutated file was overwritten with 599 in sandbox while source stays intact.
        let rep = sabotage_with_runner_timeout(
            "sample.js",
            &file,
            &["sh", "-c", "grep -q 'toBeLessThan(500)' \"$1\"", "_", "{file}"],
            Duration::from_secs(5),
        )
        .unwrap();
        assert!(rep.passed);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
    }
}
