//! Serves the Bug Zoo, a small shop with planted faults, and scores what was reported about it.

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use std::path::PathBuf;
use t3rnel_power_testing_bugzoo::{build_router, score, BugZooMode, Reported};

#[derive(Parser)]
#[command(name = "t3pt-bugzoo", version, about)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Serve the shop on this computer until stopped.
    Serve {
        /// Serve the version without the planted faults.
        #[arg(long)]
        clean: bool,
        /// The address to listen on. The planted faults are real: keep it private.
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        #[arg(long, default_value_t = 4700)]
        port: u16,
    },
    /// Score a JSON file: {"defective": [{"title", "path", "details"}], "clean": [...]}.
    Score { file: PathBuf },
}

#[tokio::main]
async fn main() -> Result<()> {
    match Cli::parse().cmd {
        Cmd::Serve { clean, host, port } => {
            let listener = tokio::net::TcpListener::bind((host.as_str(), port)).await?;
            println!("Bug Zoo on http://{}", listener.local_addr()?);
            let mode = if clean { BugZooMode::Clean } else { BugZooMode::Defective };
            axum::serve(listener, build_router(mode)).await?;
        }
        Cmd::Score { file } => {
            let text = std::fs::read_to_string(&file).with_context(|| file.display().to_string())?;
            let reported: Reported = serde_json::from_str(&text).context("not a report file")?;
            println!("{}", serde_json::to_string_pretty(&score(&reported))?);
        }
    }
    Ok(())
}
