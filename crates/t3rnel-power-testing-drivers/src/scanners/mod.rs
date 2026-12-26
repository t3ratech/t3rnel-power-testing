//! Gateway-gated external security, supply-chain, TLS, performance, and accessibility scanner adapters.

pub mod adapters;
pub mod sarif;

pub use adapters::*;
pub use sarif::*;

use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::process::Stdio;
use std::time::{Duration, Instant};
use t3rnel_power_testing_core::{
    ActionClass, EnvironmentTag, Finding, FindingId, FindingStatus, ProjectId, RunId, SurfaceId,
};
use tokio::process::Command;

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
    "TRIVY_CACHE_DIR",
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
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScannerExecution {
    pub kind: ScannerKind,
    pub findings: Vec<ScannerFinding>,
    pub raw_output_bytes: usize,
    pub exit_code: Option<i32>,
    pub duration_ms: u64,
}

/// Runs one installed scanner with a time limit, if policy allows it against this environment, and
/// reads its findings. A scanner that produced no readable report is an error, never a clean scan.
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

    let program = which::which(&bin_name)
        .ok()
        .or_else(|| meta.alt_binary.and_then(|b| which::which(b).ok()))
        .ok_or_else(|| format!("scanner '{}' is not installed", meta.id))?;

    let timeout_secs = req.timeout_secs.unwrap_or(meta.default_timeout_secs).max(5);
    let started = Instant::now();

    let mut cmd = Command::new(&program);
    cmd.args(&bin_args)
        // Some scanners take settings from the folder they start in.
        .current_dir(tmp_dir.path())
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

    let report = [out_file, tmp_dir.path().join("results_sarif.sarif")]
        .iter()
        .find_map(|f| std::fs::read_to_string(f).ok().filter(|s| !s.trim().is_empty()))
        .unwrap_or_else(|| String::from_utf8_lossy(&output.stdout).into_owned());
    let failed = |why: &str| {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let mut last: Vec<&str> = stderr.lines().rev().filter(|l| !l.trim().is_empty()).take(5).collect();
        last.reverse();
        format!("scanner '{}' {why} ({}): {}", meta.id, output.status, last.join(" | "))
    };
    if report.trim().is_empty() && !output.status.success() {
        return Err(failed("wrote no report"));
    }
    let findings = if meta.supports_sarif {
        parse_sarif(meta.id, &report).map_err(|_| failed("wrote a report that is not SARIF"))?
    } else {
        parse_native_output(req.kind, &report, &req.target)
    };

    Ok(ScannerExecution {
        kind: req.kind,
        findings,
        raw_output_bytes: report.len(),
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
    fn trivy_does_not_give_up_before_the_limit_it_is_run_with() {
        let (_, args) = build_scanner_command(
            ScannerKind::Trivy,
            "/src",
            std::path::Path::new("/tmp/out.sarif"),
            std::path::Path::new("/tmp"),
        )
        .unwrap();
        let at = args.iter().position(|a| a == "--timeout").expect("a limit of its own");
        assert_eq!(args[at + 1], "60m");
        assert_eq!(args.last().unwrap(), "/src");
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
        };
        assert!(run_scanner(&req_prod).await.is_err());

        let req_unauth = ScannerRequest {
            kind: ScannerKind::Sqlmap,
            target: "http://127.0.0.1:8080/search?q=1".into(),
            environment: EnvironmentTag::Local,
            hostile_authorized: false,
            timeout_secs: Some(30),
        };
        assert!(run_scanner(&req_unauth).await.is_err());
    }
}
