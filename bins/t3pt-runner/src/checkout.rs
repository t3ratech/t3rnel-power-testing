//! Checks out one commit with the customer's own Git access. Nothing from the repository is run.

use anyhow::{bail, Context, Result};
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;

const GIT_LIMIT: Duration = Duration::from_secs(600);

/// Fills the operator's clone address. The service names the repository, never the host.
pub fn clone_address(template: &str, repo_ref: &str) -> Result<String> {
    let safe = !repo_ref.is_empty()
        && repo_ref.split('/').all(|part| {
            !part.is_empty()
                && !part.starts_with(['.', '-'])
                && part.chars().all(|c| c.is_ascii_alphanumeric() || "._-{} ".contains(c))
        });
    if !safe {
        bail!("the repository name '{repo_ref}' is not one this runner checks out");
    }
    if !template.contains("{repo}") {
        bail!("the clone address must contain {{repo}}, for example https://github.com/{{repo}}.git");
    }
    Ok(template.replace("{repo}", repo_ref))
}

async fn git(dir: &Path, args: &[&str]) -> Result<()> {
    let run = Command::new("git")
        // Links in the repository become plain files, and none of its hooks run.
        .args(["-c", "core.symlinks=false", "-c", "core.hooksPath=/dev/null"])
        .args(args)
        .current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .context("git did not start; is it installed?")?;
    let out = tokio::time::timeout(GIT_LIMIT, run.wait_with_output()).await.context("git took longer than 10 minutes")??;
    if !out.status.success() {
        bail!("git {} failed: {}", args[0], String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

pub async fn check_out(dir: &Path, address: &str, commit: &str, branch: &str) -> Result<()> {
    if !(7..=64).contains(&commit.len()) || !commit.chars().all(|c| c.is_ascii_hexdigit()) {
        bail!("'{commit}' is not a commit ID");
    }
    git(dir, &["init", "--quiet"]).await?;
    git(dir, &["remote", "add", "--", "origin", address]).await?;
    // Most hosts give out one commit by its full ID. Otherwise the branch that holds it is fetched.
    if commit.len() >= 40 && git(dir, &["fetch", "--quiet", "--depth=1", "--no-tags", "origin", commit]).await.is_ok() {
        return git(dir, &["checkout", "--quiet", "--detach", commit]).await;
    }
    git(dir, &["fetch", "--quiet", "--no-tags", "origin", &format!("refs/heads/{branch}")]).await?;
    git(dir, &["checkout", "--quiet", "--detach", commit]).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_service_cannot_choose_the_host_or_escape_the_address() {
        let github = "https://github.com/{repo}.git";
        assert_eq!(clone_address(github, "acme/shop").unwrap(), "https://github.com/acme/shop.git");
        for bad in ["", "../etc", "acme/../../x", "-u/x", "acme/shop?x=1", "a@evil.example/x", "https://evil.example/x"] {
            assert!(clone_address(github, bad).is_err(), "{bad}");
        }
        assert!(clone_address("https://github.com/acme/shop.git", "acme/shop").is_err());
    }
}
