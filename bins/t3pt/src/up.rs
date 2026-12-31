//! `t3pt up`: the engine, its database and a demo shop with planted faults, with secrets made on this
//! machine, and a first test of the shop.

use crate::commands::Client;
use crate::finish::closing_words;
use anyhow::{bail, Context, Result};
use rand::RngCore;
use serde_json::{json, Value};
use std::path::Path;

const COMPOSE: &str = include_str!("../../../packaging/docker-compose.yml");
const DEMO: &str = include_str!("../../../packaging/docker-compose.demo.yml");
const SECRETS: [&str; 3] = ["T3PT_PG_PASSWORD", "T3PT_API_TOKEN", "T3PT_VAULT_MASTER_KEY"];
const API: &str = "http://127.0.0.1:8080";
const DEMO_URL: &str = "http://demo:4700";

/// The value of `key` in an environment file.
fn value<'a>(env: &'a str, key: &str) -> Option<&'a str> {
    env.lines().find_map(|line| line.strip_prefix(key)?.strip_prefix('=')).filter(|v| !v.is_empty())
}

/// The environment file with every secret present and the images matching this program. A secret
/// that is already there is never changed: the database and the vault were made with it.
fn environment(existing: &str) -> String {
    let mut lines: Vec<String> = existing.lines().filter(|l| !l.starts_with("T3PT_VERSION=")).map(String::from).collect();
    for key in SECRETS {
        if value(existing, key).is_none() {
            let mut bytes = [0u8; 32];
            rand::rngs::OsRng.fill_bytes(&mut bytes);
            lines.retain(|l| !l.starts_with(&format!("{key}=")));
            lines.push(format!("{key}={}", hex::encode(bytes)));
        }
    }
    lines.push(format!("T3PT_VERSION={}", env!("CARGO_PKG_VERSION")));
    lines.join("\n") + "\n"
}

/// Write a file only its owner can read.
fn write_private(path: &Path, text: &str) -> Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path).and_then(|mut f| f.write_all(text.as_bytes())).with_context(|| path.display().to_string())
}

/// The files `docker compose` needs, written into `dir`; returns the environment file's text.
fn prepare(dir: &Path) -> Result<String> {
    std::fs::create_dir_all(dir).with_context(|| dir.display().to_string())?;
    let env_path = dir.join(".env");
    let existing = match std::fs::read_to_string(&env_path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => bail!("{}: {e}", env_path.display()),
    };
    let env = environment(&existing);
    write_private(&env_path, &env)?;
    std::fs::write(dir.join("docker-compose.yml"), COMPOSE)?;
    std::fs::write(dir.join("docker-compose.demo.yml"), DEMO)?;
    Ok(env)
}

fn start(dir: &Path) -> Result<()> {
    let status = std::process::Command::new("docker")
        .args(["compose", "--project-name", "t3pt", "--env-file", ".env", "-f", "docker-compose.yml", "-f", "docker-compose.demo.yml", "up", "-d", "--wait"])
        .current_dir(dir)
        .status()
        .context("Docker is needed: install it with its compose plugin")?;
    if !status.success() {
        bail!("docker compose could not start the engine ({status}); `docker compose -p t3pt logs` says why");
    }
    Ok(())
}

/// The id of the demo project, made on the first use.
async fn demo_project(c: &Client) -> Result<String> {
    let list = c.get("/api/v1/projects").await?;
    let found = list["projects"].as_array().into_iter().flatten().find(|p| p["name"] == "demo");
    if let Some(id) = found.and_then(|p| p["id"].as_str()) {
        return Ok(id.to_string());
    }
    let made = c.post("/api/v1/projects", &json!({"name": "demo", "description": "The demo shop with planted faults"})).await?;
    let id = made["id"].as_str().or_else(|| made["project"]["id"].as_str()).context("the engine did not return the project's id")?.to_string();
    c.post(&format!("/api/v1/projects/{id}/surfaces"), &json!({"name": "shop", "kind": "web_consumer", "base": DEMO_URL})).await?;
    Ok(id)
}

/// Start everything and, when a language model is configured, test the demo shop to the end.
pub async fn up(home: &Path) -> Result<()> {
    let dir = home.join("stack");
    let env = prepare(&dir)?;
    println!("Starting the engine, its database and the demo shop...");
    start(&dir)?;
    let token = value(&env, "T3PT_API_TOKEN").context("no API token in the environment file")?;
    let session = home.join("session.token");
    if !session.exists() {
        write_private(&session, token)?;
    }
    println!("The engine is running at {API}. Its secrets are in {}.", dir.join(".env").display());
    let model = std::env::var("T3PT_LLM_API_KEY").ok().filter(|v| !v.is_empty()).or_else(|| value(&env, "T3PT_LLM_API_KEY").map(String::from));
    if model.is_none() {
        println!("Testing needs a language model. Set T3PT_LLM_API_KEY and run `t3pt up` again. For another provider than OpenAI also set T3PT_LLM_BASE_URL, T3PT_MODEL_FAST, T3PT_MODEL_REASONING and T3PT_MODEL_VISION.");
        return Ok(());
    }
    let c = Client { base: API.into(), token: Some(token.to_string()), http: reqwest::Client::new() };
    let project = demo_project(&c).await?;
    let created = c.post(&format!("/api/v1/projects/{project}/runs"), &json!({"name": "first-run", "max_cycles": 6, "auto_start": true})).await?;
    let run = created["run"]["id"].as_str().context("the engine did not return the run's id")?.to_string();
    if created["launched"] != Value::Bool(true) {
        bail!("the run was recorded but not launched; `t3pt doctor` says what is missing");
    }
    println!("Testing the demo shop (run {run}). Findings appear as they are proved...");
    let (state, findings) = crate::finish::wait_for(&c, &run).await?;
    println!("{}", closing_words(&state, &project, &run, &findings));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_made_once_and_kept() {
        let first = environment("T3PT_LLM_API_KEY=mine\n");
        for key in SECRETS {
            assert_eq!(value(&first, key).map(str::len), Some(64), "{key}");
        }
        assert_eq!(value(&first, "T3PT_LLM_API_KEY"), Some("mine"));
        assert_eq!(environment(&first), first, "a second start changes nothing");
        assert_ne!(value(&environment(""), "T3PT_API_TOKEN"), value(&first, "T3PT_API_TOKEN"));
        let filled = environment("T3PT_API_TOKEN=\n");
        assert_eq!(value(&filled, "T3PT_API_TOKEN").map(str::len), Some(64));
        assert_eq!(filled.matches("T3PT_API_TOKEN=").count(), 1);
    }

    #[test]
    fn the_stack_folder_holds_the_compose_files_and_a_private_environment() {
        let tmp = tempfile::tempdir().unwrap();
        let env = prepare(tmp.path()).unwrap();
        assert_eq!(prepare(tmp.path()).unwrap(), env);
        let demo = std::fs::read_to_string(tmp.path().join("docker-compose.demo.yml")).unwrap();
        assert!(demo.contains("t3pt-bugzoo") && demo.contains("4700") && !demo.contains("ports:"), "the faulty shop is not published");
        assert!(std::fs::read_to_string(tmp.path().join("docker-compose.yml")).unwrap().contains("postgres:"));
        let compose = std::fs::read_to_string(tmp.path().join("docker-compose.yml")).unwrap();
        for name in ["T3PT_MODEL_FAST", "T3PT_MODEL_REASONING", "T3PT_MODEL_VISION"] {
            assert_eq!(compose.matches(&format!("{name}: ${{{name}:-}}")).count(), 2, "{name} reaches the server and the worker");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(tmp.path().join(".env")).unwrap().permissions().mode() & 0o777, 0o600);
        }
    }
}
