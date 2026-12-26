//! A runner on the customer's machine: it takes the organisation's queued scans one at a time.

use crate::checkout::{check_out, clone_address};
use crate::keys::{ed25519_public_pem, seal_for_project};
use crate::scan::{scan, Report};
use crate::service::{is_final, Job, Refused, Service};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::time::Duration;
use t3rnel_power_testing_core::generate_ed25519_keypair;
use tracing::{error, info, warn};
use zeroize::Zeroizing;

/// The service takes a job back 90 seconds after the last sign of life.
const HEARTBEAT: Duration = Duration::from_secs(30);

/// Who this runner is. Kept in one file that only its owner can read.
#[derive(Serialize, Deserialize)]
pub struct Identity {
    pub service: String,
    pub runner_id: String,
    token: Zeroizing<String>,
    signing_key_hex: Zeroizing<String>,
}

impl Identity {
    pub async fn register(service_url: &str, api_token: &str, name: &str, file: &Path) -> Result<Self> {
        let service = Service::new(service_url)?;
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
        }
        // Opened before registering, so that no runner is registered whose identity cannot be kept.
        let mut out = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(file)
            .with_context(|| format!("cannot create {}; this machine may be registered already", file.display()))?;
        let (secret, public) = generate_ed25519_keypair();
        let registered = match service.register(api_token, name, &ed25519_public_pem(&public)).await {
            Ok(registered) => registered,
            Err(e) => {
                std::fs::remove_file(file)?;
                return Err(e);
            }
        };
        let me = Self {
            service: service_url.into(),
            runner_id: registered.runner_id,
            token: registered.runner_token.into(),
            signing_key_hex: hex::encode(*secret).into(),
        };
        out.write_all(Zeroizing::new(serde_json::to_string_pretty(&me)?).as_bytes())?;
        Ok(me)
    }

    pub fn load(file: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(file)
            .with_context(|| format!("cannot read {}; run `t3pt-runner register` first", file.display()))?;
        serde_json::from_str(&Zeroizing::new(text)).with_context(|| format!("{} is damaged", file.display()))
    }

    fn signing_key(&self) -> Result<Zeroizing<[u8; 32]>> {
        let mut key = Zeroizing::new([0u8; 32]);
        hex::decode_to_slice(self.signing_key_hex.as_bytes(), &mut *key).context("the runner's signing key is damaged")?;
        Ok(key)
    }
}

/// Keeps the job while `work` runs, and stops the work when the service has given the job away.
async fn while_holding<T>(
    service: &Service,
    token: &str,
    job_id: &str,
    work: impl std::future::Future<Output = T>,
) -> Result<T> {
    tokio::pin!(work);
    loop {
        tokio::select! {
            done = &mut work => return Ok(done),
            () = tokio::time::sleep(HEARTBEAT) => match service.heartbeat(token, job_id).await {
                Err(e) if is_final(&e) => return Err(e.context("the service took the scan back")),
                Err(e) => warn!("no sign of life sent: {e:#}"),
                Ok(()) => {}
            }
        }
    }
}

async fn check_out_and_scan(job: &Job, clone_url: &str) -> Result<Report> {
    let dir = tempfile::tempdir()?;
    check_out(dir.path(), &clone_address(clone_url, &job.repo_ref)?, &job.commit_sha, &job.branch).await?;
    scan(dir.path(), &job.repo_ref, &job.commit_sha).await
}

async fn work_on(service: &Service, me: &Identity, job: &Job, clone_url: &str) -> Result<()> {
    let project_key =
        job.project_public_key_pem.as_deref().context("the project of this scan has no key to seal the result to")?;
    let (mut report, error_code) =
        match while_holding(service, &me.token, &job.id, check_out_and_scan(job, clone_url)).await? {
            Ok(report) => (report, None),
            Err(e) => {
                error!("scan {} failed: {e:#}", job.id);
                // The reason may name private paths, so only the sealed part holds it.
                (Report::failed(&job.repo_ref, &job.commit_sha, format!("{e:#}")), Some("SCAN_FAILED"))
            }
        };
    let sealed = seal_for_project(project_key, &job.project_id, &report.to_bytes()?)?;
    let key = me.signing_key()?;
    let mut wait = Duration::from_secs(2);
    loop {
        match service.send_result(&me.token, &key, &job.id, &report.summary, &sealed, error_code).await {
            Ok(()) => return Ok(()),
            Err(e) if is_final(&e) || wait > HEARTBEAT => return Err(e),
            Err(e) => warn!("the result was not sent, trying again: {e:#}"),
        }
        tokio::time::sleep(wait).await;
        wait *= 2;
    }
}

/// Takes scans until stopped, or at most one with `once`. Returns how many it finished.
pub async fn run(me: &Identity, clone_url: &str, every: Duration, once: bool) -> Result<usize> {
    clone_address(clone_url, "owner/name")?;
    let service = Service::new(&me.service)?;
    loop {
        let took_one = match service.claim(&me.token).await {
            Ok(Some(job)) => {
                info!("scan {} of {} at {}", job.id, job.repo_ref, job.commit_sha);
                match work_on(&service, me, &job, clone_url).await {
                    Err(e) if once => return Err(e),
                    Err(e) => error!("scan {} was not delivered: {e:#}", job.id),
                    Ok(()) => info!("scan {} is finished", job.id),
                }
                true
            }
            Ok(None) => false,
            Err(e) if once => return Err(e),
            Err(e) if e.downcast_ref::<Refused>().is_some_and(|r| r.status == 401) => {
                bail!("{e:#}. This runner was removed or its token was replaced; register it again");
            }
            Err(e) => {
                warn!("no scan taken: {e:#}");
                false
            }
        };
        if once {
            return Ok(usize::from(took_one));
        }
        if !took_one {
            tokio::time::sleep(every).await;
        }
    }
}
