//! One scan inside the customer's CI pipeline. The pipeline proves which repository it runs for with
//! the identity token its host signs, so no secret is stored.

use crate::keys::seal_for_project;
use crate::scan::{scan, Report, Summary};
use crate::service::{PipelineResult, Service, DEFAULT_SERVICE};
use anyhow::{bail, Context, Result};
use std::path::Path;

enum Token {
    /// GitHub gives the token out on request.
    Ask { url: String, bearer: String },
    Given(String),
}

struct Pipeline {
    provider: &'static str,
    repository: String,
    commit: String,
    branch: String,
    token: Token,
}

/// Reads which CI host this is from the variables it sets.
fn detect(var: impl Fn(&str) -> Option<String>) -> Result<Pipeline> {
    let need = |name: &str, hint: &str| {
        var(name).filter(|v| !v.is_empty()).with_context(|| format!("{name} is not set. {hint}"))
    };
    let pipeline = |provider, [repository, commit, branch]: [&str; 3], token| -> Result<Pipeline> {
        Ok(Pipeline {
            provider,
            repository: need(repository, "")?,
            commit: need(commit, "")?,
            branch: var(branch).unwrap_or_else(|| "main".into()),
            token,
        })
    };
    if var("GITHUB_ACTIONS").is_some() {
        let hint = "Give the job the permission `id-token: write`.";
        let token = Token::Ask {
            url: need("ACTIONS_ID_TOKEN_REQUEST_URL", hint)?,
            bearer: need("ACTIONS_ID_TOKEN_REQUEST_TOKEN", hint)?,
        };
        return pipeline("github", ["GITHUB_REPOSITORY", "GITHUB_SHA", "GITHUB_REF_NAME"], token);
    }
    if var("GITLAB_CI").is_some() {
        let token = Token::Given(need("T3PT_ID_TOKEN", "Add it under `id_tokens:` in the job.")?);
        return pipeline("gitlab", ["CI_PROJECT_PATH", "CI_COMMIT_SHA", "CI_COMMIT_REF_NAME"], token);
    }
    if var("BITBUCKET_BUILD_NUMBER").is_some() {
        let token = Token::Given(need("BITBUCKET_STEP_OIDC_TOKEN", "Add `oidc: true` to the step.")?);
        return pipeline("bitbucket", ["BITBUCKET_REPO_FULL_NAME", "BITBUCKET_COMMIT", "BITBUCKET_BRANCH"], token);
    }
    bail!("this is not a GitHub, GitLab or Bitbucket pipeline")
}

/// Scans `dir` and uploads the result. Returns the scan's ID and its counts.
pub async fn run(
    service_url: &str,
    organisation: &str,
    dir: &Path,
    var: impl Fn(&str) -> Option<String>,
) -> Result<(String, Summary)> {
    let pipeline = detect(var)?;
    let service = Service::new(service_url)?;
    let (mut report, failure) = match scan(dir, &pipeline.repository, &pipeline.commit).await {
        Ok(report) => (report, None),
        Err(e) => (Report::failed(&pipeline.repository, &pipeline.commit, format!("{e:#}")), Some(e)),
    };

    // Signed in after the scan, because GitHub's token lives for minutes only.
    let identity = match pipeline.token {
        Token::Given(token) => token,
        Token::Ask { url, bearer } => {
            let audience = format!("{DEFAULT_SERVICE}/org/{organisation}");
            service.github_identity(&url, &bearer, &audience).await.context("GitHub gave no identity token")?
        }
    };
    let signed_in = service.pipeline_sign_in(pipeline.provider, &identity).await?;
    let sealed = seal_for_project(&signed_in.project_public_key_pem, &signed_in.project_id, &report.to_bytes()?)?;
    let result = PipelineResult {
        commit_sha: &pipeline.commit,
        branch: &pipeline.branch,
        status: if failure.is_some() { "failed" } else { "completed" },
        summary: &report.summary,
        sealed_result: &sealed,
    };
    let sent = service.send_pipeline_result(&signed_in.run_token, &result).await?;
    match failure {
        Some(e) => Err(e.context(format!("scan {} failed", sent.scan_id))),
        None => Ok((sent.scan_id, report.summary)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(vars: &[(&str, &str)]) -> Result<Pipeline> {
        detect(|name| vars.iter().find(|(k, _)| *k == name).map(|(_, v)| v.to_string()))
    }

    #[test]
    fn each_host_is_recognised_and_a_missing_token_says_how_to_add_it() {
        let gitlab =
            with(&[("GITLAB_CI", "true"), ("T3PT_ID_TOKEN", "t"), ("CI_PROJECT_PATH", "a/b"), ("CI_COMMIT_SHA", "abc")])
                .unwrap();
        assert_eq!((gitlab.provider, gitlab.repository.as_str(), gitlab.branch.as_str()), ("gitlab", "a/b", "main"));
        for (host, hint) in [("GITHUB_ACTIONS", "id-token: write"), ("BITBUCKET_BUILD_NUMBER", "oidc: true")] {
            let err = with(&[(host, "1")]).err().unwrap().to_string();
            assert!(err.contains(hint), "{err}");
        }
        assert!(with(&[]).is_err());
    }
}
