//! Gateway-gated external security, supply-chain, TLS, performance, and accessibility scanner adapters.

pub mod adapters;
pub mod sarif;

pub use adapters::*;
pub use sarif::*;

use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::process::Stdio;
use std::time::{Duration, Instant};
use t3rnel_power_testing_core::{
    ActionClass, EnvironmentTag, Finding, FindingId, FindingStatus, ProjectId, RunId, SurfaceId,
};
use tokio::process::Command;

pub const SCANNER_CONTAINER_IMAGE: &str = "ghcr.io/t3ratech/t3pt-scanners:0.1.0";

const SCANNER_ENV_ALLOWLIST: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LANG",
    "LC_ALL",
    "TMPDIR",
    "TEMP",
    "TMP",
    "SSL_CERT_FILE",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScannerRequest {
    pub kind: ScannerKind,
    pub target: String,
    pub environment: EnvironmentTag,
    #[serde(default)]
    pub hostile_authorized: bool,
    #[serde(default)]
    pub timeout_secs: Option<u64>,
    #[serde(default)]
    pub prefer_docker: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScannerExecution {
    pub kind: ScannerKind,
    pub runner: String,
    pub findings: Vec<ScannerFinding>,
    pub raw_output_bytes: usize,
    pub exit_code: Option<i32>,
    pub duration_ms: u64,
}

/// Validates action-class & environment policy, executes the scanner binary (or non-root
/// pinned scanner container) with a bounded timeout, and parses SARIF/native output.
pub async fn run_scanner(req: &ScannerRequest) -> Result<ScannerExecution, String> {
    let meta = req.kind.meta();
    if !meta.action_class.allowed_on(req.environment) {
        return Err(format!(
            "scanner '{}' ({:?}) is not allowed against '{}' environment",
            meta.id,
            meta.action_class,
            req.environment.as_str()
        ));
    }
    if meta.action_class == ActionClass::Hostile && !req.hostile_authorized {
        return Err(format!(
            "hostile scanner '{}' requires explicit hostile authorization",
            meta.id
        ));
    }

    let tmp_dir = tempfile::tempdir().map_err(|e| format!("scanner tempdir: {e}"))?;
    let out_file = tmp_dir.path().join("report.out");
    let (bin_name, bin_args) =
        build_scanner_command(req.kind, &req.target, &out_file, tmp_dir.path())?;

    let resolved_local = which::which(&bin_name)
        .ok()
        .or_else(|| meta.alt_binary.and_then(|b| which::which(b).ok()));

    let use_docker = (req.prefer_docker || resolved_local.is_none())
        && which::which("docker").is_ok();

    let (program, args, runner_label): (PathBuf, Vec<String>, String) =
        if !use_docker {
            let local_path = resolved_local.ok_or_else(|| {
                format!(
                    "scanner '{}' binary not found on PATH (and docker fallback unavailable)",
                    meta.id
                )
            })?;
            (local_path, bin_args, "local".into())
        } else {
            let docker_bin = which::which("docker")
                .map_err(|e| format!("docker binary lookup failed: {e}"))?;
            let mount_arg = format!("{}:/work", tmp_dir.path().display());
            let mut d_args = vec![
                "run".into(),
                "--rm".into(),
                "--user".into(),
                "10001:10001".into(),
                "--cap-drop=ALL".into(),
                "--security-opt=no-new-privileges".into(),
                "-v".into(),
                mount_arg,
                SCANNER_CONTAINER_IMAGE.into(),
                bin_name,
            ];
            let tmp_str = tmp_dir.path().to_string_lossy().into_owned();
            for a in bin_args {
                d_args.push(a.replace(&tmp_str, "/work"));
            }
            (docker_bin, d_args, format!("docker:{}", SCANNER_CONTAINER_IMAGE))
        };

    let timeout_secs = req.timeout_secs.unwrap_or(meta.default_timeout_secs).max(5);
    let started = Instant::now();

    let mut cmd = Command::new(&program);
    cmd.args(&args)
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for key in SCANNER_ENV_ALLOWLIST {
        if let Ok(val) = std::env::var(key) {
            cmd.env(key, val);
        }
    }

    let child = cmd
        .spawn()
        .map_err(|e| format!("failed spawning scanner '{}': {e}", meta.id))?;
    let output = tokio::time::timeout(Duration::from_secs(timeout_secs), child.wait_with_output())
        .await
        .map_err(|_| format!("scanner '{}' timed out after {}s", meta.id, timeout_secs))?
        .map_err(|e| format!("scanner '{}' process error: {e}", meta.id))?;

    let raw_text = std::fs::read_to_string(&out_file)
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| String::from_utf8_lossy(&output.stdout).into_owned());
    let raw_output_bytes = raw_text.len();

    let findings = if meta.supports_sarif {
        parse_sarif(meta.id, &raw_text).unwrap_or_else(|_| {
            parse_native_output(req.kind, &raw_text, &req.target)
        })
    } else {
        parse_native_output(req.kind, &raw_text, &req.target)
    };

    Ok(ScannerExecution {
        kind: req.kind,
        runner: runner_label,
        findings,
        raw_output_bytes,
        exit_code: output.status.code(),
        duration_ms: started.elapsed().as_millis() as u64,
    })
}

/// Converts normalized `ScannerFinding`s into core `Finding` candidates for Judge/RedTeam correlation.
pub fn to_core_findings(
    project_id: ProjectId,
    run_id: RunId,
    surface: Option<SurfaceId>,
    exec: &ScannerExecution,
) -> Vec<Finding> {
    let now = Utc::now();
    exec.findings
        .iter()
        .map(|sf| {
            let mut tags = Vec::new();
            if !sf.cwe_ids.is_empty() {
                tags.push(format!("CWE: {}", sf.cwe_ids.join(", ")));
            }
            if !sf.owasp_tags.is_empty() {
                tags.push(format!("OWASP: {}", sf.owasp_tags.join(", ")));
            }
            let loc_str = match (&sf.location, sf.line) {
                (Some(loc), Some(line)) => format!("{} ({}:{})", sf.message, loc, line),
                (Some(loc), None) => format!("{} ({})", sf.message, loc),
                _ => sf.message.clone(),
            };
            let description = if tags.is_empty() {
                loc_str
            } else {
                format!("{loc_str} [{}]", tags.join(" | "))
            };
            Finding {
                id: FindingId::new(),
                project_id,
                run_id,
                cycle: None,
                title: format!("[{}] {}", sf.tool, sf.title),
                description,
                severity: sf.severity,
                status: FindingStatus::Candidate,
                source: format!("scanner:{}", sf.tool),
                surface,
                state_fingerprint: sf.fingerprint.clone(),
                repro: sf
                    .location
                    .iter()
                    .map(|l| format!("Inspect target/location {}", l))
                    .collect(),
                evidence: Vec::new(),
                judge: None,
                flake: None,
                module: sf.location.clone(),
                claim_ids: vec![],
                owner_hint: None,
                created_at: now,
                updated_at: now,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_contains_all_18_scanners_with_safe_commands() {
        let reg = scanner_registry();
        assert_eq!(reg.len(), 18);
        let tmp = std::env::temp_dir();
        let out = tmp.join("test.sarif");
        for meta in reg {
            let (prog, args) =
                build_scanner_command(meta.kind, "https://staging.example.com", &out, &tmp)
                    .expect("command args");
            assert_eq!(prog, meta.binary);
            assert!(!args.is_empty());
        }
    }

    #[test]
    fn rejects_flag_injection_and_shell_metacharacters() {
        assert!(validate_target_arg("-evil-flag").is_err());
        assert!(validate_target_arg("https://example.com;rm -rf /").is_err());
        assert!(validate_target_arg("https://example.com|cat /etc/passwd").is_err());
        assert!(validate_target_arg("https://staging.example.com/api").is_ok());
    }

    #[tokio::test]
    async fn refuses_hostile_scanners_on_production_or_without_authorization() {
        let req_prod = ScannerRequest {
            kind: ScannerKind::Nuclei,
            target: "https://example.com".into(),
            environment: EnvironmentTag::Production,
            hostile_authorized: true,
            timeout_secs: Some(30),
            prefer_docker: false,
        };
        assert!(run_scanner(&req_prod).await.is_err());

        let req_unauth = ScannerRequest {
            kind: ScannerKind::Sqlmap,
            target: "http://127.0.0.1:8080/search?q=1".into(),
            environment: EnvironmentTag::Local,
            hostile_authorized: false,
            timeout_secs: Some(30),
            prefer_docker: false,
        };
        assert!(run_scanner(&req_unauth).await.is_err());
    }
}
