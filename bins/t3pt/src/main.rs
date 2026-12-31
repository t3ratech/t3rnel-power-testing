//! t3pt — CLI client for the T3rnel Power Testing v1 API.

#![warn(clippy::too_many_lines)]

mod commands;
mod extra_commands;
mod finish;
mod pack;
mod up;

use anyhow::Result;
use clap::{Parser, Subcommand};
use commands::{dispatch, urlencoding, Client};
use t3rnel_power_testing_core::resolve_home_dir;

#[derive(Parser)]
#[command(name = "t3pt", about = "T3rnel Power Testing CLI", version)]
pub(crate) struct Cli {
    /// API base URL.
    #[arg(long, env = "T3PT_API", default_value = "http://127.0.0.1:8080")]
    pub(crate) api: String,
    /// Bearer token for API authentication (falls back to ~/.t3pt/session.token).
    #[arg(long, env = "T3PT_TOKEN")]
    pub(crate) token: Option<String>,
    #[command(subcommand)]
    pub(crate) cmd: Cmd,
}

#[derive(Subcommand)]
pub(crate) enum Cmd {
    /// Start the engine, its database and a demo shop with planted faults, then test the shop.
    Up,
    /// API & storage health check.
    Health,
    /// Driver, database, encrypted vault, and LLM diagnostics.
    Probes,
    /// Full host readiness check (drivers, git, docker, vault, DB, LLM).
    Doctor,
    /// Encrypted secrets vault (write-only metadata).
    Vault {
        #[command(subcommand)]
        cmd: VaultCmd,
    },
    /// Project commands.
    Project {
        #[command(subcommand)]
        cmd: ProjectCmd,
    },
    /// Target surface commands.
    Surface {
        #[command(subcommand)]
        cmd: SurfaceCmd,
    },
    /// Run lifecycle commands.
    Run {
        #[command(subcommand)]
        cmd: RunCmd,
    },
    /// Scheduled recurring verification runs.
    Schedule {
        #[command(subcommand)]
        cmd: ScheduleCmd,
    },
    /// Document ingest.
    Doc {
        #[command(subcommand)]
        cmd: DocCmd,
    },
    /// Findings.
    Findings {
        #[command(subcommand)]
        cmd: FindingsCmd,
    },
    /// Claims.
    Claims {
        #[command(subcommand)]
        cmd: ClaimsCmd,
    },
    /// Operator inbox.
    Inbox {
        #[command(subcommand)]
        cmd: InboxCmd,
    },
    /// Journeys.
    Journey {
        #[command(subcommand)]
        cmd: JourneyCmd,
    },
    /// Personas.
    Persona {
        #[command(subcommand)]
        cmd: PersonaCmd,
    },
    /// Knowledge search.
    Search {
        project_id: String,
        query: String,
        #[arg(long, default_value_t = 10)]
        limit: i64,
    },
    /// List agent roles and live registrations.
    Agents,
    /// Compiled tests.
    Tests {
        #[command(subcommand)]
        cmd: TestsCmd,
    },
    /// Agent prompt proposals (versioned, linted, eval-gated, human-approved).
    Prompt {
        #[command(subcommand)]
        cmd: PromptCmd,
    },
    /// Render a run report (json | md | html | sarif | junit).
    Report {
        run_id: String,
        #[arg(long, default_value = "json")]
        format: String,
    },
    /// Run a calibration benchmark suite (e.g. `t3pt eval bugzoo --mode defective`).
    Eval {
        #[arg(default_value = "bugzoo")]
        target: String,
        #[arg(long, default_value = "defective")]
        mode: String,
    },
    /// Execute a sandboxed CodeMode script against typed `t3pt.*` SDK helpers.
    Code {
        #[arg(long)]
        script: Option<String>,
        #[arg(long)]
        file: Option<String>,
        #[arg(long)]
        params: Option<String>,
        #[arg(long)]
        read_only: bool,
    },
    /// Operator chat & live run-steering messages.
    Chat {
        #[command(subcommand)]
        cmd: ChatCmd,
    },
    /// Encrypted sync of findings and lessons between your machines.
    Sync {
        #[command(subcommand)]
        cmd: SyncCmd,
    },
    /// Tracker integrations (`t3pt integrations add|list|test`).
    Integrations {
        #[command(subcommand)]
        cmd: IntegrationsCmd,
    },
    /// Connectors catalog and binary installer (`t3pt connectors list|get`).
    Connectors {
        #[command(subcommand)]
        cmd: ConnectorsCmd,
    },
    /// Knowledge packs from the marketplace (`t3pt pack install|list|remove`).
    Pack {
        #[command(subcommand)]
        cmd: pack::PackCmd,
    },
}

#[derive(Subcommand)]
pub(crate) enum IntegrationsCmd {
    List,
    Add {
        name: String,
        #[arg(long, default_value = "t3c")]
        kind: String,
        #[arg(long, default_value = "zoho-projects")]
        platform: String,
    },
    Test,
}

#[derive(Subcommand)]
pub(crate) enum ConnectorsCmd {
    List,
    Get {
        #[arg(default_value = "t3c")]
        name: String,
    },
}

#[derive(Subcommand)]
pub(crate) enum VaultCmd {
    List,
    Set {
        name: String,
        secret: String,
        #[arg(long, default_value = "openai")]
        provider: String,
    },
    Delete {
        name: String,
    },
}

#[derive(Subcommand)]
pub(crate) enum ProjectCmd {
    List,
    Create {
        name: String,
        #[arg(long, default_value = "")]
        description: String,
    },
    Get {
        id: String,
    },
    /// Verify project scope ownership via .well-known, dns_txt, or signed attestation.
    ScopeVerify {
        id: String,
        target_url: String,
        #[arg(long, default_value = "well_known")]
        mode: String,
        #[arg(long)]
        expected_token: Option<String>,
    },
    /// Fetch 3D Surface x Module x CheckFamily Rating Cube & baseline diff.
    Ratings {
        id: String,
        #[arg(long)]
        run_id: Option<String>,
    },
    /// Pin (or clear when --run-id omitted) a baseline run for drift comparisons.
    PinBaseline {
        id: String,
        #[arg(long)]
        run_id: Option<String>,
    },
}

#[derive(Subcommand)]
pub(crate) enum SurfaceCmd {
    List {
        project_id: String,
    },
    Create {
        project_id: String,
        name: String,
        #[arg(long, default_value = "web.consumer")]
        kind: String,
        #[arg(long)]
        base: Option<String>,
        #[arg(long)]
        package: Option<String>,
        #[arg(long)]
        driver: Option<String>,
        #[arg(long, default_value = "local")]
        env: String,
    },
    /// One-shot latest run summary, observations, findings, claims, and ratings for a surface.
    Latest {
        project_id: String,
        surface: String,
    },
}

#[derive(Subcommand)]
pub(crate) enum RunCmd {
    List {
        project_id: String,
    },
    Create {
        project_id: String,
        name: String,
        #[arg(long, default_value_t = 50)]
        max_cycles: u32,
        #[arg(long)]
        auto_start: bool,
    },
    Get {
        id: String,
    },
    Start {
        id: String,
    },
    Pause {
        id: String,
    },
    Resume {
        id: String,
    },
    Stop {
        id: String,
    },
    /// Emergency stop all active runs.
    KillAll,
    /// Set run state (draft|preflight|mapping|running|paused|stopped|failed).
    State {
        id: String,
        state: String,
        #[arg(long)]
        cycle: Option<u32>,
    },
    /// Tail events.
    Events {
        id: String,
        #[arg(long, default_value_t = 50)]
        limit: i64,
        #[arg(long, default_value_t = 0)]
        since_seq: i64,
    },
    /// Stream events continuously.
    Watch {
        id: String,
    },
    /// Emit a live operator steering instruction into an active run.
    Steer {
        id: String,
        message: String,
        #[arg(long)]
        role: Option<String>,
        #[arg(long)]
        surface: Option<String>,
    },
}

#[derive(Subcommand)]
pub(crate) enum ScheduleCmd {
    List {
        project_id: String,
    },
    Create {
        project_id: String,
        name: String,
        #[arg(long)]
        cron: Option<String>,
        #[arg(long)]
        interval_secs: Option<i64>,
        #[arg(long, default_value_t = 12)]
        max_cycles: u32,
        #[arg(long)]
        disabled: bool,
    },
    Pause {
        id: String,
    },
    Resume {
        id: String,
    },
    Delete {
        id: String,
    },
}

#[derive(Subcommand)]
pub(crate) enum DocCmd {
    Ingest {
        project_id: String,
        title: String,
        #[arg(long)]
        doc_type: Option<String>,
        #[arg(long)]
        version: Option<String>,
        #[arg(long, default_value = "cli")]
        source: String,
        file: String,
    },
}

#[derive(Subcommand)]
pub(crate) enum FindingsCmd {
    List {
        project_id: String,
        #[arg(long)]
        status: Option<String>,
        #[arg(long)]
        surface_id: Option<String>,
        #[arg(long)]
        run_id: Option<String>,
        #[arg(long)]
        severity: Option<String>,
    },
    Get {
        id: String,
    },
    /// Record a bug as it was seen: no cause, no fix, no progress. Those follow as notes
    Report {
        project_id: String,
        title: String,
        /// What was seen and what was expected
        #[arg(long)]
        description: String,
        #[arg(long)]
        severity: Option<String>,
        /// One step to see it again; repeat for more
        #[arg(long)]
        step: Vec<String>,
    },
    /// Add to a finding's history: a cause, a fix, a release
    Note {
        id: String,
        note: String,
    },
    Set {
        id: String,
        status: String,
        #[arg(long)]
        severity: Option<String>,
        /// Why, or what was done
        #[arg(long)]
        note: Option<String>,
    },
    Waive {
        id: String,
        reason: String,
        #[arg(long, default_value = "operator")]
        waived_by: String,
    },
    Export {
        id: String,
        #[arg(long, default_value = "zoho-projects")]
        to: String,
    },
}

#[derive(Subcommand)]
pub(crate) enum ClaimsCmd {
    List {
        project_id: String,
        #[arg(long)]
        verdict: Option<String>,
        #[arg(long)]
        surface_id: Option<String>,
    },
    Get {
        id: String,
    },
    Verdict {
        id: String,
        verdict: String,
        #[arg(long)]
        reason: Option<String>,
    },
}

#[derive(Subcommand)]
pub(crate) enum InboxCmd {
    List,
    Ask {
        project_id: String,
        question: String,
        #[arg(long)]
        run_id: Option<String>,
        #[arg(long)]
        blocking: bool,
        #[arg(long)]
        option: Vec<String>,
    },
    Answer {
        id: String,
        answer: String,
    },
}

#[derive(Subcommand)]
pub(crate) enum JourneyCmd {
    List {
        project_id: String,
    },
    Create {
        project_id: String,
        file: String,
    },
    Run {
        id: String,
        #[arg(long)]
        run_id: Option<String>,
    },
}

#[derive(Subcommand)]
pub(crate) enum PersonaCmd {
    List {
        project_id: String,
    },
    Create {
        project_id: String,
        name: String,
        #[arg(long)]
        role: Option<String>,
        #[arg(long)]
        credential_ref: Vec<String>,
        #[arg(long)]
        notes: Option<String>,
    },
}

#[derive(Subcommand)]
pub(crate) enum TestsCmd {
    List {
        project_id: String,
    },
    Create {
        project_id: String,
        name: String,
        #[arg(long, default_value = "playwright")]
        emitter: String,
        #[arg(long)]
        repo_path: Option<String>,
        #[arg(long)]
        rel_path: Option<String>,
    },
    Sabotage {
        id: String,
        project_id: String,
    },
}

#[derive(Subcommand)]
pub(crate) enum PromptCmd {
    List {
        #[arg(long)]
        subject: Option<String>,
    },
    Active,
    Propose {
        subject: String,
        file: String,
        #[arg(long)]
        proposed_by: Option<String>,
    },
    Approve {
        id: String,
        #[arg(long)]
        decided_by: Option<String>,
    },
    Reject {
        id: String,
        #[arg(long)]
        decided_by: Option<String>,
    },
}

#[derive(Subcommand)]
pub(crate) enum ChatCmd {
    Threads {
        #[arg(long)]
        project_id: Option<String>,
    },
    Send {
        message: String,
        #[arg(long)]
        thread_id: Option<String>,
        #[arg(long)]
        project_id: Option<String>,
        #[arg(long)]
        run_id: Option<String>,
        #[arg(long)]
        role: Option<String>,
    },
}

#[derive(Subcommand)]
pub(crate) enum SyncCmd {
    /// Show whether this machine and project are connected to the cloud.
    Status {
        #[arg(long)]
        project_id: Option<String>,
    },
    /// Encrypt new and changed findings and lessons here and store them in the cloud.
    Push {
        project_id: String,
        /// The project's ID in the customer portal; needed once.
        #[arg(long)]
        cloud_project_id: Option<String>,
        #[arg(long)]
        stack_tag: Option<String>,
    },
    /// Fetch the project's cloud copy, decrypt it here and add what is new.
    Pull {
        project_id: String,
        /// The project's ID in the customer portal; needed once.
        #[arg(long)]
        cloud_project_id: Option<String>,
        #[arg(long)]
        stack_tag: Option<String>,
        #[arg(long)]
        limit: Option<usize>,
    },
    /// Delete the project's items from the cloud: all of them, one stack or one item.
    #[command(group = clap::ArgGroup::new("what").required(true))]
    Delete {
        project_id: String,
        #[arg(long, group = "what")]
        all: bool,
        #[arg(long, group = "what")]
        stack_tag: Option<String>,
        #[arg(long, group = "what")]
        id: Option<String>,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    if let Cmd::Up = cli.cmd {
        return up::up(&resolve_home_dir()).await;
    }
    let token = resolve_cli_token(cli.token);
    let client = Client {
        base: cli.api.trim_end_matches('/').to_string(),
        token,
        http: reqwest::Client::new(),
    };
    if let Cmd::Report { run_id, format } = &cli.cmd {
        if !format.eq_ignore_ascii_case("json") {
            let text = client
                .get_text(&format!(
                    "/api/v1/runs/{}/report?format={}",
                    run_id,
                    urlencoding(format)
                ))
                .await?;
            println!("{}", text);
            return Ok(());
        }
    }
    let about_work = matches!(cli.cmd, Cmd::Project { .. } | Cmd::Run { .. });
    let out = dispatch(&client, cli.cmd).await?;
    println!("{}", serde_json::to_string_pretty(&out)?);
    if about_work {
        if let Some(warning) = client.get("/api/v1/health").await.ok().as_ref().and_then(model_outage_warning) {
            eprintln!("{warning}");
        }
    }
    Ok(())
}

/// What to tell someone who looks at a project or run while no language model answers.
fn model_outage_warning(health: &serde_json::Value) -> Option<String> {
    let outage = &health["model_outage"];
    let since = outage["since"].as_str()?;
    let last_try = outage["last_try"].as_str().unwrap_or("unknown");
    Some(format!(
        "WARNING: no language model answers since {since} (last tried {last_try}). Testing waits and \
         goes on by itself; `t3pt doctor` says what each model did."
    ))
}

pub(crate) fn resolve_cli_token(explicit: Option<String>) -> Option<String> {
    if let Some(t) = explicit.filter(|s| !s.trim().is_empty()) {
        return Some(t);
    }
    let session_file = resolve_home_dir().join("session.token");
    std::fs::read_to_string(session_file)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

#[cfg(test)]
mod model_outage_tests {
    use super::model_outage_warning;
    use serde_json::json;

    #[test]
    fn an_outage_is_named_with_its_beginning() {
        let down = json!({"model_outage": {"since": "2030-01-01T10:00:00Z", "last_try": "2030-01-01T11:00:00Z"}});
        assert!(model_outage_warning(&down).unwrap().contains("since 2030-01-01T10:00:00Z"));
        assert_eq!(model_outage_warning(&json!({"model_outage": null})), None);
    }
}
