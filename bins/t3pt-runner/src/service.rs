//! The calls this program makes to the Power Testing service.

use crate::scan::Summary;
use anyhow::{bail, Context, Result};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::time::Duration;
use t3rnel_power_testing_core::ed25519_sign;

pub const DEFAULT_SERVICE: &str = "https://power-testing.t3ratech.co.zw";

#[derive(Clone)]
pub struct Service {
    base: String,
    http: reqwest::Client,
}

/// The service answered, and the answer was no.
#[derive(Debug)]
pub struct Refused {
    pub status: u16,
    pub message: String,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the service answered {}: {}", self.status, self.message)
    }
}
impl std::error::Error for Refused {}

/// Whether asking again cannot help.
pub fn is_final(e: &anyhow::Error) -> bool {
    e.downcast_ref::<Refused>().is_some_and(|r| r.status < 500 && r.status != 429)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub id: String,
    pub project_id: String,
    pub repo_ref: String,
    pub commit_sha: String,
    pub branch: String,
    pub project_public_key_pem: Option<String>,
}

#[derive(Deserialize)]
struct Claim {
    job: Option<Job>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Registered {
    pub runner_id: String,
    pub runner_token: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PipelineSignIn {
    pub run_token: String,
    pub project_id: String,
    pub project_public_key_pem: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PipelineUpload {
    pub scan_id: String,
}

/// A struct, not a JSON map: the signature covers `summary` with its fields in the order they are sent.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RunnerResult<'a> {
    job_id: &'a str,
    status: &'a str,
    summary: &'a Summary,
    sealed_bundle_ciphertext: &'a str,
    signature_hex: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    error_code: Option<&'a str>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PipelineResult<'a> {
    pub commit_sha: &'a str,
    pub branch: &'a str,
    pub status: &'a str,
    pub summary: &'a Summary,
    pub sealed_result: &'a str,
}

impl Service {
    pub fn new(base: &str) -> Result<Self> {
        let url = url::Url::parse(base).context("the service address is not a URL")?;
        let local = matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"));
        if url.scheme() != "https" && !local {
            bail!("the service address must start with https://");
        }
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(concat!("t3pt-runner/", env!("CARGO_PKG_VERSION")))
            .build()?;
        Ok(Self { base: base.trim_end_matches('/').into(), http })
    }

    async fn post<T: DeserializeOwned>(&self, path: &str, token: Option<&str>, body: &impl Serialize) -> Result<T> {
        let mut req = self.http.post(format!("{}{path}", self.base)).json(body);
        if let Some(token) = token {
            req = req.bearer_auth(token);
        }
        let res = req.send().await?;
        let status = res.status();
        let text = res.text().await?;
        if !status.is_success() {
            let message = serde_json::from_str::<serde_json::Value>(&text)
                .ok()
                .and_then(|v| Some(v.pointer("/error/message")?.as_str()?.to_string()))
                .unwrap_or_else(|| "no reason given".into());
            return Err(Refused { status: status.as_u16(), message }.into());
        }
        serde_json::from_str(&text)
            .with_context(|| format!("the service sent an answer to {path} that this version does not understand"))
    }

    pub async fn register(&self, api_token: &str, name: &str, public_key_pem: &str) -> Result<Registered> {
        let body = serde_json::json!({
            "name": name,
            "capabilities": ["static"],
            "publicKeyPem": public_key_pem,
            "version": env!("CARGO_PKG_VERSION"),
        });
        self.post("/v1/runners/register", Some(api_token), &body).await
    }

    pub async fn claim(&self, token: &str) -> Result<Option<Job>> {
        Ok(self.post::<Claim>("/v1/runners/claim", Some(token), &serde_json::json!({})).await?.job)
    }

    pub async fn heartbeat(&self, token: &str, job_id: &str) -> Result<()> {
        let body = serde_json::json!({ "jobId": job_id });
        self.post::<serde_json::Value>("/v1/runners/heartbeat", Some(token), &body).await.map(|_| ())
    }

    pub async fn send_result(
        &self,
        token: &str,
        signing_key: &[u8; 32],
        job_id: &str,
        summary: &Summary,
        sealed: &str,
        error_code: Option<&str>,
    ) -> Result<()> {
        let status = if error_code.is_some() { "failed" } else { "completed" };
        let signed = format!("{job_id}:{status}:{}:{sealed}", serde_json::to_string(summary)?);
        let body = RunnerResult {
            job_id,
            status,
            summary,
            sealed_bundle_ciphertext: sealed,
            signature_hex: hex::encode(ed25519_sign(signing_key, signed.as_bytes())),
            error_code,
        };
        self.post::<serde_json::Value>("/v1/runners/result", Some(token), &body).await.map(|_| ())
    }

    pub async fn pipeline_sign_in(&self, provider: &str, identity_token: &str) -> Result<PipelineSignIn> {
        let body = serde_json::json!({ "provider": provider, "jwt": identity_token });
        self.post("/v1/oidc/run-token", None, &body).await
    }

    pub async fn send_pipeline_result(&self, run_token: &str, result: &PipelineResult<'_>) -> Result<PipelineUpload> {
        self.post("/v1/ci/results", Some(run_token), result).await
    }

    /// Asks GitHub Actions for this run's identity token.
    pub async fn github_identity(&self, request_url: &str, request_token: &str, audience: &str) -> Result<String> {
        #[derive(Deserialize)]
        struct Identity {
            value: String,
        }
        let mut url = url::Url::parse(request_url)?;
        url.query_pairs_mut().append_pair("audience", audience);
        let res = self.http.get(url).bearer_auth(request_token).send().await?.error_for_status()?;
        Ok(res.json::<Identity>().await?.value)
    }
}
