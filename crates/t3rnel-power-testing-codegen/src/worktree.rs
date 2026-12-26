//! Isolated git worktree & branch manager with strict canonical/anti-symlink path confinement
//! and secret-diff scanning.

use anyhow::{bail, Result};
use regex::Regex;
use sha2::{Digest, Sha512};
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

#[derive(Debug, Clone)]
pub struct WorktreeHandle {
    pub repo_root: PathBuf,
    pub worktree_dir: PathBuf,
    pub branch: String,
    pub is_git_worktree: bool,
}

#[derive(Debug, Clone)]
pub struct CommitResult {
    pub branch: String,
    pub committed_files: Vec<PathBuf>,
    pub commit_sha: Option<String>,
}

const ALLOWED_DIR_PREFIXES: &[&str] = &[
    "tests",
    "test",
    "e2e",
    "__tests__",
    ".maestro",
    "playwright",
    "specs",
];

const ALLOWED_TEST_SUFFIXES: &[&str] = &[
    ".spec.ts",
    ".spec.js",
    ".test.ts",
    ".test.js",
    ".http.test.ts",
    ".k6.js",
    ".test.json",
];

const BLOCKED_SEGMENTS: &[&str] = &[
    ".git",
    ".github",
    ".gitlab",
    ".circleci",
    "node_modules",
    "target",
    ".env",
];

const BLOCKED_FILENAMES: &[&str] = &[
    "package.json",
    "package-lock.json",
    "cargo.toml",
    "cargo.lock",
    "pyproject.toml",
    "go.mod",
    "dockerfile",
    "makefile",
];

fn secret_patterns() -> &'static [(&'static str, Regex)] {
    static PATS: OnceLock<Vec<(&'static str, Regex)>> = OnceLock::new();
    PATS.get_or_init(|| {
        [
            ("openai-or-stripe-key", r"(?i)(sk|rk)-(proj-|live-|test-)?[A-Za-z0-9_\-]{18,}"),
            ("stripe-live-key", r"(?i)(sk_live|rk_live|pk_live)_[A-Za-z0-9]{16,}"),
            ("google-api-key", r"AIza[0-9A-Za-z\-_]{35}"),
            ("github-token", r"(ghp_[A-Za-z0-9]{24,}|github_pat_[A-Za-z0-9_]{30,})"),
            ("aws-access-key", r"AKIA[0-9A-Z]{16}"),
            ("jwt-token", r"eyJ[A-Za-z0-9_\-]{20,}\.[A-Za-z0-9_\-]{20,}"),
            ("pem-private-key", r"-----BEGIN [A-Z ]*PRIVATE KEY-----"),
            ("bearer-token", r"(?i)bearer\s+[A-Za-z0-9\-._~+/]{20,}"),
            ("url-userinfo", r"https?://[^/\s:@]+:[^/\s@]+@"),
            (
                "literal-credential",
                r#"(?i)(api[_-]?key|secret|password|passwd|token)\s*[:=]\s*['"][^'"]{12,}['"]"#,
            ),
        ]
        .iter()
        .filter_map(|(label, p)| Regex::new(p).ok().map(|re| (*label, re)))
        .collect()
    })
}

/// Validates that a relative destination path sits inside an approved test directory
/// and matches an approved generated-test extension, rejecting traversal, workflows,
/// manifests, and YAML outside `.maestro/`.
pub fn validate_test_path(rel: &Path) -> Result<()> {
    if rel.is_absolute() {
        bail!("generated test path must be relative: {}", rel.display());
    }
    let normalized = rel.to_string_lossy().replace('\\', "/");
    if normalized.trim().is_empty() || normalized.contains('\0') {
        bail!("empty or invalid generated test path");
    }
    for comp in rel.components() {
        match comp {
            Component::Normal(seg) => {
                let seg_str = seg.to_string_lossy();
                let seg_l = seg_str.to_ascii_lowercase();
                if BLOCKED_SEGMENTS.contains(&seg_l.as_str()) {
                    bail!("blocked path segment '{}' in {}", seg_str, rel.display());
                }
            }
            _ => {
                bail!("unsafe path component in generated test path: {}", rel.display());
            }
        }
    }

    let lower = normalized.to_ascii_lowercase();
    let filename = rel
        .file_name()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if BLOCKED_FILENAMES.contains(&filename.as_str()) {
        bail!("manifest/build file '{}' cannot be emitted by test writer", rel.display());
    }

    let first_seg = lower.split('/').next().unwrap_or("");
    let is_yaml = lower.ends_with(".yaml") || lower.ends_with(".yml");
    if is_yaml {
        if first_seg != ".maestro" {
            bail!(
                "YAML files may only be emitted under .maestro/ (rejected {})",
                rel.display()
            );
        }
        return Ok(());
    }

    let in_allowed_dir = ALLOWED_DIR_PREFIXES.contains(&first_seg);
    let has_test_suffix = ALLOWED_TEST_SUFFIXES.iter().any(|sfx| lower.ends_with(sfx));
    if !in_allowed_dir || !has_test_suffix {
        bail!(
            "path '{}' violates generated-test allowlist (expected tests/**, e2e/**, playwright/**, specs/** with *.spec.*/*.test.*/*.k6.js)",
            rel.display()
        );
    }
    Ok(())
}

/// Resolves `base` canonically and ensures `rel` traverses no symlinks or parent escapes.
pub fn resolve_confined_dest(base: &Path, rel: &Path) -> Result<PathBuf> {
    validate_test_path(rel)?;
    let canonical_base = std::fs::canonicalize(base)
        .map_err(|e| anyhow::anyhow!("cannot canonicalize base '{}': {}", base.display(), e))?;

    let mut cur = canonical_base.clone();
    let comps: Vec<_> = rel.components().collect();
    for (idx, comp) in comps.iter().enumerate() {
        let Component::Normal(seg) = comp else {
            bail!("unsafe component in {}", rel.display());
        };
        cur.push(seg);
        if let Ok(meta) = std::fs::symlink_metadata(&cur) {
            if meta.file_type().is_symlink() {
                bail!("refusing to traverse or overwrite symlink at {}", cur.display());
            }
            if idx + 1 < comps.len() && meta.is_file() {
                bail!("parent path '{}' is a file", cur.display());
            }
            let real = std::fs::canonicalize(&cur)?;
            if !real.starts_with(&canonical_base) {
                bail!("path '{}' escapes canonical base", cur.display());
            }
        }
    }
    Ok(cur)
}

/// Scans arbitrary diff or file content for raw secret material without logging secret values.
pub fn scan_text_for_secrets(text: &str) -> Vec<String> {
    let mut hits = Vec::new();
    for (label, re) in secret_patterns() {
        for m in re.find_iter(text) {
            let digest = hex::encode(&Sha512::digest(m.as_str().as_bytes())[..4]);
            hits.push(format!("{label}[sha:{digest}]"));
        }
    }
    hits
}

fn ensure_no_symlink_components(path: &Path) -> Result<()> {
    let mut cur = PathBuf::new();
    for comp in path.components() {
        cur.push(comp);
        if let Ok(meta) = std::fs::symlink_metadata(&cur) {
            if meta.file_type().is_symlink() {
                bail!("symlink component rejected in path '{}'", cur.display());
            }
        }
    }
    Ok(())
}

pub fn prepare_worktree(repo_root: &Path, run_id: &str) -> Result<WorktreeHandle> {
    let canonical_root = std::fs::canonicalize(repo_root)
        .map_err(|e| anyhow::anyhow!("invalid repo root '{}': {}", repo_root.display(), e))?;
    let safe_run: String = run_id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '-' })
        .collect();
    let safe_run = if safe_run.trim_matches('-').is_empty() {
        "run".to_string()
    } else {
        safe_run
    };
    let branch = format!("t3pt/tests/{}", safe_run);
    let is_git = canonical_root.join(".git").exists();
    if !is_git {
        return Ok(WorktreeHandle {
            repo_root: canonical_root.clone(),
            worktree_dir: canonical_root,
            branch,
            is_git_worktree: false,
        });
    }

    let wt_parent = canonical_root.join(".t3pt-worktrees");
    ensure_no_symlink_components(&wt_parent)?;
    std::fs::create_dir_all(&wt_parent)?;
    let worktree_dir = wt_parent.join(&safe_run);

    if worktree_dir.exists() {
        let canonical_wt = std::fs::canonicalize(&worktree_dir)?;
        if !canonical_wt.starts_with(&canonical_root) {
            bail!("worktree path escaped repository root");
        }
        return Ok(WorktreeHandle {
            repo_root: canonical_root,
            worktree_dir: canonical_wt,
            branch,
            is_git_worktree: true,
        });
    }

    // Check whether branch exists so `-b` is used cleanly without force-moving an existing branch (`-B`).
    let branch_exists = Command::new("git")
        .args(["-c", "core.hooksPath=/dev/null", "-C"])
        .arg(&canonical_root)
        .args(["rev-parse", "--verify", &format!("refs/heads/{branch}")])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);

    let out = if branch_exists {
        Command::new("git")
            .args(["-c", "core.hooksPath=/dev/null", "-C"])
            .arg(&canonical_root)
            .args(["worktree", "add"])
            .arg(&worktree_dir)
            .arg(&branch)
            .output()
    } else {
        Command::new("git")
            .args(["-c", "core.hooksPath=/dev/null", "-C"])
            .arg(&canonical_root)
            .args(["worktree", "add", "-b", &branch])
            .arg(&worktree_dir)
            .output()
    }
    .map_err(|e| anyhow::anyhow!("failed to execute git worktree add: {e}"))?;

    if !out.status.success() {
        bail!(
            "git worktree add failed closed for {}: {}",
            branch,
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }

    let canonical_wt = std::fs::canonicalize(&worktree_dir)?;
    Ok(WorktreeHandle {
        repo_root: canonical_root,
        worktree_dir: canonical_wt,
        branch,
        is_git_worktree: true,
    })
}

/// Writes generated files after verifying strict canonical/anti-symlink confinement and zero secrets,
/// then optionally commits on the isolated git worktree branch with hooks disabled.
pub fn write_confined_and_commit(
    handle: &WorktreeHandle,
    files: &[(PathBuf, String)],
    commit_message: &str,
    perform_commit: bool,
) -> Result<CommitResult> {
    let mut written = Vec::new();
    for (rel_path, content) in files {
        let full = resolve_confined_dest(&handle.worktree_dir, rel_path)?;
        let secret_hits = scan_text_for_secrets(content);
        if !secret_hits.is_empty() {
            bail!(
                "aborted test emit to {}: {}",
                rel_path.display(),
                secret_hits.join("; ")
            );
        }
        if let Some(parent) = full.parent() {
            std::fs::create_dir_all(parent)?;
            let real_parent = std::fs::canonicalize(parent)?;
            let real_wt = std::fs::canonicalize(&handle.worktree_dir)?;
            if !real_parent.starts_with(&real_wt) {
                bail!("parent directory escaped worktree root");
            }
        }
        if let Ok(meta) = std::fs::symlink_metadata(&full) {
            if meta.file_type().is_symlink() {
                bail!("refusing to write through symlink {}", full.display());
            }
        }
        std::fs::write(&full, content)?;
        written.push(rel_path.clone());
    }

    let mut commit_sha = None;
    if perform_commit && handle.is_git_worktree && !written.is_empty() {
        for rel in &written {
            let add_out = Command::new("git")
                .args(["-c", "core.hooksPath=/dev/null", "-C"])
                .arg(&handle.worktree_dir)
                .args(["add", "--"])
                .arg(rel)
                .output()?;
            if !add_out.status.success() {
                bail!(
                    "git add failed for {}: {}",
                    rel.display(),
                    String::from_utf8_lossy(&add_out.stderr)
                );
            }
        }
        let diff_out = Command::new("git")
            .args(["-c", "core.hooksPath=/dev/null", "-C"])
            .arg(&handle.worktree_dir)
            .args(["diff", "--cached"])
            .output()?;
        let diff_text = String::from_utf8_lossy(&diff_out.stdout);
        let diff_secrets = scan_text_for_secrets(&diff_text);
        if !diff_secrets.is_empty() {
            let _ = Command::new("git")
                .args(["-c", "core.hooksPath=/dev/null", "-C"])
                .arg(&handle.worktree_dir)
                .args(["reset", "HEAD"])
                .output();
            bail!("secret-diff abort triggered: {}", diff_secrets.join("; "));
        }
        let commit_out = Command::new("git")
            .args(["-c", "core.hooksPath=/dev/null", "-C"])
            .arg(&handle.worktree_dir)
            .args(["commit", "--no-verify", "-m", commit_message])
            .output()?;
        if !commit_out.status.success() {
            bail!(
                "git commit failed: {}",
                String::from_utf8_lossy(&commit_out.stderr).trim()
            );
        }
        if let Ok(rev) = Command::new("git")
            .args(["-c", "core.hooksPath=/dev/null", "-C"])
            .arg(&handle.worktree_dir)
            .args(["rev-parse", "HEAD"])
            .output()
        {
            let sha = String::from_utf8_lossy(&rev.stdout).trim().to_string();
            if !sha.is_empty() {
                commit_sha = Some(sha);
            }
        }
    }

    Ok(CommitResult {
        branch: handle.branch.clone(),
        committed_files: written,
        commit_sha,
    })
}
