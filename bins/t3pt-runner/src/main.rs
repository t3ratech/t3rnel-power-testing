//! t3pt-runner: scans code where the code already is, on the customer's machine or in their pipeline.

use anyhow::{Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use std::path::{Path, PathBuf};
use std::time::Duration;
use t3pt_runner::{keys::RecoveryKey, pipeline, service::DEFAULT_SERVICE, worker::Identity};
use t3rnel_power_testing_core::Severity;
use zeroize::Zeroizing;

#[derive(Parser)]
#[command(name = "t3pt-runner", version, about = "Scans your code on your own machine or in your own pipeline")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Register this machine as a runner of your organisation. Reads an API token from T3PT_API_TOKEN.
    Register {
        #[arg(long)]
        name: String,
        #[arg(long, env = "T3PT_SERVICE_URL", default_value = DEFAULT_SERVICE)]
        service: String,
        /// Where to keep this runner's identity [default: ~/.t3pt/runner.json]
        #[arg(long, env = "T3PT_RUNNER_FILE")]
        file: Option<PathBuf>,
    },
    /// Take your organisation's queued scans until stopped.
    Run {
        /// How this machine reaches your repositories, for example https://github.com/{repo}.git
        #[arg(long, env = "T3PT_CLONE_URL")]
        clone_url: String,
        /// This runner's identity [default: ~/.t3pt/runner.json]
        #[arg(long, env = "T3PT_RUNNER_FILE")]
        file: Option<PathBuf>,
        /// Take at most one scan, then stop.
        #[arg(long)]
        once: bool,
        /// Seconds to wait before asking for a new scan again.
        #[arg(long, default_value_t = 30, value_parser = clap::value_parser!(u64).range(5..))]
        every: u64,
    },
    /// Scan this checkout inside a GitHub, GitLab or Bitbucket pipeline and send the sealed result.
    Ci {
        /// Your organisation ID, shown in the portal.
        #[arg(long, env = "T3PT_ORGANISATION")]
        organisation: String,
        #[arg(long, default_value = ".")]
        path: PathBuf,
        /// End with exit code 2 when there is a finding this severe or worse.
        #[arg(long)]
        fail_on: Option<Level>,
        #[arg(long, env = "T3PT_SERVICE_URL", default_value = DEFAULT_SERVICE)]
        service: String,
    },
    /// Open a sealed result downloaded from the portal, and print the report.
    Open {
        result: PathBuf,
        /// A file with the recovery key the portal showed when the project was created.
        #[arg(long)]
        recovery_key: PathBuf,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum Level {
    Critical,
    High,
    Medium,
    Low,
}

impl From<Level> for Severity {
    fn from(level: Level) -> Self {
        match level {
            Level::Critical => Severity::Critical,
            Level::High => Severity::High,
            Level::Medium => Severity::Medium,
            Level::Low => Severity::Low,
        }
    }
}

fn identity_file(given: Option<PathBuf>) -> Result<PathBuf> {
    match given {
        Some(file) => Ok(file),
        None => Ok(Path::new(&std::env::var("HOME").context("HOME is not set; use --file")?).join(".t3pt/runner.json")),
    }
}

fn read(file: &Path) -> Result<Zeroizing<String>> {
    Ok(std::fs::read_to_string(file).with_context(|| format!("cannot read {}", file.display()))?.into())
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt().with_writer(std::io::stderr).with_target(false).init();
    match Cli::parse().command {
        Command::Register { name, service, file } => {
            let file = identity_file(file)?;
            let token = std::env::var("T3PT_API_TOKEN").context("set T3PT_API_TOKEN to an API token from the portal")?;
            let me = Identity::register(&service, &Zeroizing::new(token), &name, &file).await?;
            println!("Runner {} is registered. Its identity is in {}.", me.runner_id, file.display());
        }
        Command::Run { clone_url, file, once, every } => {
            let me = Identity::load(&identity_file(file)?)?;
            let finished = t3pt_runner::worker::run(&me, &clone_url, Duration::from_secs(every), once).await?;
            println!("{}", if finished == 0 { "No scan was waiting." } else { "The scan is finished." });
        }
        Command::Ci { organisation, path, fail_on, service } => {
            let (scan_id, summary) =
                pipeline::run(&service, &organisation, &path, |name| std::env::var(name).ok()).await?;
            let f = &summary.findings;
            println!(
                "Scan {scan_id}: {} critical, {} high, {} medium, {} low ({}).",
                f.critical,
                f.high,
                f.medium,
                f.low,
                summary.tools.join(", ")
            );
            if fail_on.is_some_and(|level| summary.has_at_least(level.into())) {
                std::process::exit(2);
            }
        }
        Command::Open { result, recovery_key } => {
            let report = RecoveryKey::parse(&read(&recovery_key)?)?.open(&read(&result)?)?;
            let report: serde_json::Value = serde_json::from_slice(&report)?;
            println!("{}", serde_json::to_string_pretty(&report)?);
        }
    }
    Ok(())
}
