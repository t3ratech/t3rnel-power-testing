//! t3pt-runner — the pull runner for hosted jobs. Hosted jobs are not offered yet, so this program takes none;
//! the protocol it will speak is in the library.

use anyhow::Result;
use clap::{Parser, Subcommand};
use t3pt_runner::IsolationPolicy;

#[derive(Parser)]
#[command(name = "t3pt-runner", about = "T3rnel Power Testing pull runner (hosted jobs are not available yet)")]
struct Cli {
    #[command(subcommand)]
    cmd: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Validate the isolation policy jobs would run under.
    CheckIsolation,
}

fn main() -> Result<()> {
    match Cli::parse().cmd {
        Commands::CheckIsolation => {
            let policy = IsolationPolicy::default();
            policy.validate()?;
            println!(
                "isolation ok: uid={}, ro={}, caps_dropped={}, net={}",
                policy.unprivileged_uid,
                policy.read_only_rootfs,
                policy.drop_all_caps,
                policy.execution_network_mode()
            );
        }
    }
    Ok(())
}
