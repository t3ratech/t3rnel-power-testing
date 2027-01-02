//! `t3pt-audit check <url>` looks at one website and prints what is wrong with it, `t3pt-audit extension <dir>` does it
//! for an unpacked browser extension, and `t3pt-audit serve` audits websites
//! for jobs from a service.

use anyhow::Context;
use clap::{Parser, Subcommand};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;
use t3rnel_power_testing_audit::service::{serve, Service};
use t3rnel_power_testing_audit::extension;
use t3rnel_power_testing_audit::{find_chrome, run, AddressPolicy, Job, Options, Problem, Reporter, State};

#[derive(Parser)]
#[command(name = "t3pt-audit", version, about = "A quick audit of a public website in a real browser, with fixed checks and no AI model")]
struct Cli {
    /// Chrome or Chromium to use [default: the one in PATH]
    #[arg(long, global = true, env = "T3PT_AUDIT_CHROME")]
    chrome: Option<PathBuf>,
    /// User agent for every request [default: a browser's, followed by this program's name and address]
    #[arg(long, global = true)]
    user_agent: Option<String>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Audit one website and print every problem as soon as it is confirmed
    Check {
        url: String,
        #[arg(long, default_value_t = 5)]
        max_problems: usize,
        #[arg(long, default_value_t = 300)]
        max_seconds: u64,
        #[arg(long, default_value_t = 15)]
        max_pages: usize,
        /// Check ids to leave out, such as SEO-001
        #[arg(long, value_delimiter = ',')]
        skip: Vec<String>,
        /// Print one JSON object a line
        #[arg(long)]
        json: bool,
        /// Save the pictures here, named after the check
        #[arg(long)]
        pictures: Option<PathBuf>,
    },
    /// Check an unpacked browser extension: its manifest, and each of its pages opened in Chrome
    Extension {
        /// The folder that holds manifest.json
        dir: PathBuf,
        /// Show the browser window
        #[arg(long)]
        headed: bool,
        /// Print the report as JSON
        #[arg(long)]
        json: bool,
    },
    /// Take jobs from a service, one at a time. The key comes from T3PT_AUDIT_KEY
    Serve {
        /// The service, such as https://example.com
        #[arg(long)]
        service: String,
        /// Seconds between two questions for work, at least 5
        #[arg(long, default_value_t = 10)]
        every: u64,
        /// The name this worker gives itself
        #[arg(long, default_value = "worker")]
        worker: String,
    },
}

struct Screen {
    json: bool,
    pictures: Option<PathBuf>,
    told: usize,
}

impl Reporter for Screen {
    async fn start(&mut self, fingerprint: Option<&str>, final_url: &str, title: &str) -> bool {
        if self.json {
            println!("{}", serde_json::json!({"event": "start", "final_url": final_url, "title": title, "fingerprint": fingerprint}));
        } else {
            println!("Looking at {final_url} ({title})");
        }
        true
    }

    async fn progress(&mut self, pages: usize, checking: &str) -> bool {
        if !self.json {
            eprintln!("  {pages} pages done, now {checking}");
        }
        true
    }

    async fn problem(&mut self, p: &Problem, picture: Option<&[u8]>) -> bool {
        self.told += 1;
        let saved = picture.zip(self.pictures.as_ref()).and_then(|(bytes, dir)| {
            let file = dir.join(format!("{}.jpg", p.check_id));
            std::fs::create_dir_all(dir).and_then(|()| std::fs::write(&file, bytes)).ok().map(|()| file)
        });
        if self.json {
            let mut line = serde_json::json!(p);
            line["event"] = "problem".into();
            line["picture"] = serde_json::json!(saved);
            println!("{line}");
        } else {
            print_problem(self.told, p, saved);
        }
        true
    }
}

fn print_problem(n: usize, p: &Problem, picture: Option<PathBuf>) {
    let indent = |s: &str| s.replace('\n', "\n   ");
    println!("\n{n}. [{}] {}  ({})", p.severity.as_str(), p.title, p.check_id);
    println!("   {}\n   {}", indent(&p.description), indent(&p.impact));
    println!("   Evidence:\n   {}", indent(&p.evidence));
    println!("   See it yourself:");
    for (i, step) in p.steps.iter().enumerate() {
        println!("   {}) {step}", i + 1);
    }
    println!("   Fix: {}", indent(&p.fix));
    if let Some(code) = &p.fix_code {
        println!("   {}", indent(code));
    }
    if let Some(file) = picture {
        println!("   Picture: {}", file.display());
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<ExitCode> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .with_writer(std::io::stderr)
        .init();
    let cli = Cli::parse();
    let chrome = cli.chrome.or_else(find_chrome).context("no Chrome or Chromium found; give its path with --chrome")?;
    let options = Options { chrome, user_agent: cli.user_agent, addresses: AddressPolicy::default() };
    match cli.command {
        Command::Check { url, max_problems, max_seconds, max_pages, skip, json, pictures } => {
            let url = if url.contains("://") { url } else { format!("https://{url}") };
            let job = Job { job_id: String::new(), url, max_problems, max_seconds, max_pages, skip };
            let mut screen = Screen { json, pictures, told: 0 };
            let finish = tokio::select! {
                finish = run(&job, &options, &mut screen) => finish,
                _ = tokio::signal::ctrl_c() => None,
            };
            let Some(finish) = finish else { return Ok(ExitCode::from(130)) };
            if json {
                let mut line = serde_json::json!(finish);
                line["event"] = "finish".into();
                println!("{line}");
            } else {
                match &finish.reason {
                    Some(reason) => println!("\nNo result: {}", plain_reason(reason)),
                    None => {
                        let many = |n: usize, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
                        println!("\n{} on {} in {} seconds", many(screen.told, "problem"), many(finish.pages, "page"), finish.seconds)
                    },
                }
            }
            Ok(if finish.state == State::Done { ExitCode::SUCCESS } else { ExitCode::FAILURE })
        }
        Command::Extension { dir, headed, json } => {
            let report = extension::audit(&dir, &extension::Options { chrome: options.chrome, headed }).await?;
            if json {
                println!("{}", serde_json::to_string(&report)?);
            } else {
                println!("{} {}: {} pages opened", report.name, report.version, report.pages.len());
                for f in &report.findings {
                    println!("[{}] {}  {}: {}", f.severity.as_str(), f.check, f.place, f.detail);
                }
                println!("{} findings", report.findings.len());
            }
            let clean = report.findings.iter().all(|f| f.severity.as_str() == "low");
            Ok(if clean { ExitCode::SUCCESS } else { ExitCode::FAILURE })
        }
        Command::Serve { service, every, worker } => {
            let key = std::env::var("T3PT_AUDIT_KEY").context("T3PT_AUDIT_KEY is not set")?;
            let service = Service::new(&service, &key, &worker)?;
            let (stop, stopped) = tokio::sync::watch::channel(false);
            tokio::spawn(async move {
                let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("a signal handler");
                tokio::select! {
                    _ = term.recv() => {}
                    _ = tokio::signal::ctrl_c() => {}
                }
                let _ = stop.send(true);
            });
            serve(service, options, Duration::from_secs(every.max(5)), stopped).await;
            Ok(ExitCode::SUCCESS)
        }
    }
}

/// The short reason codes of a finish, in words a person reads.
fn plain_reason(code: &str) -> &str {
    match code {
        "empty" => "the address does not answer with a web page",
        "unreachable" => "the site could not be reached",
        "error" => "the browser stopped while checking",
        other => other,
    }
}

#[cfg(test)]
mod reason_tests {
    use super::plain_reason;

    #[test]
    fn codes_are_told_in_words_and_unknown_ones_are_kept() {
        assert_eq!(plain_reason("empty"), "the address does not answer with a web page");
        assert_eq!(plain_reason("robots"), "robots");
    }
}
