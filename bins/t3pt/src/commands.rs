//! HTTP client and subcommand dispatch helpers for `t3pt`.

use crate::extra_commands::{
    build_claims_path, build_findings_path, dispatch_chat, dispatch_code, dispatch_sync,
};
use crate::{
    ClaimsCmd, Cmd, ConnectorsCmd, DocCmd, FindingsCmd, InboxCmd, IntegrationsCmd, JourneyCmd,
    PersonaCmd, ProjectCmd, PromptCmd, RunCmd, ScheduleCmd, SurfaceCmd, TestsCmd, VaultCmd,
};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};

pub(crate) struct Client {
    pub(crate) base: String,
    pub(crate) token: Option<String>,
    pub(crate) http: reqwest::Client,
}

impl Client {
    pub(crate) async fn get(&self, path: &str) -> Result<Value> {
        self.send(self.http.get(format!("{}{}", self.base, path)))
            .await
    }

    pub(crate) async fn get_text(&self, path: &str) -> Result<String> {
        let mut req = self.http.get(format!("{}{}", self.base, path));
        if let Some(t) = &self.token {
            req = req.bearer_auth(t);
        }
        let resp = req.send().await.context("request failed")?;
        let status = resp.status();
        let text = resp.text().await?;
        if !status.is_success() {
            bail!("HTTP {}: {}", status, text);
        }
        Ok(text)
    }

    pub(crate) async fn post(&self, path: &str, body: &Value) -> Result<Value> {
        self.send(self.http.post(format!("{}{}", self.base, path)).json(body))
            .await
    }

    pub(crate) async fn patch(&self, path: &str, body: &Value) -> Result<Value> {
        self.send(self.http.patch(format!("{}{}", self.base, path)).json(body))
            .await
    }

    pub(crate) async fn delete(&self, path: &str) -> Result<Value> {
        self.send(self.http.delete(format!("{}{}", self.base, path)))
            .await
    }

    async fn send(&self, req: reqwest::RequestBuilder) -> Result<Value> {
        let req = match &self.token {
            Some(t) => req.bearer_auth(t),
            None => req,
        };
        let resp = req.send().await.context("request failed")?;
        let status = resp.status();
        let v: Value = resp
            .json()
            .await
            .unwrap_or_else(|_| json!({"raw": "non-json"}));
        if !status.is_success() {
            bail!("HTTP {}: {}", status, v);
        }
        Ok(v)
    }
}

pub(crate) async fn dispatch(c: &Client, cmd: Cmd) -> Result<Value> {
    match cmd {
        Cmd::Pack { cmd } => crate::pack::dispatch(&t3rnel_power_testing_core::resolve_home_dir(), cmd),
        Cmd::Up => bail!("`t3pt up` runs before any request to the engine"),
        Cmd::Health => c.get("/api/v1/health").await,
        Cmd::Probes => c.get("/api/v1/system/probes").await,
        Cmd::Doctor => c.get("/api/v1/system/doctor").await,
        Cmd::Vault { cmd } => dispatch_vault(c, cmd).await,
        Cmd::Project { cmd } => dispatch_project(c, cmd).await,
        Cmd::Surface { cmd } => dispatch_surface(c, cmd).await,
        Cmd::Run { cmd } => dispatch_run(c, cmd).await,
        Cmd::Schedule { cmd } => dispatch_schedule(c, cmd).await,
        Cmd::Doc { cmd } => dispatch_doc(c, cmd).await,
        Cmd::Findings { cmd } => dispatch_findings(c, cmd).await,
        Cmd::Claims { cmd } => dispatch_claims(c, cmd).await,
        Cmd::Inbox { cmd } => dispatch_inbox(c, cmd).await,
        Cmd::Journey { cmd } => dispatch_journey(c, cmd).await,
        Cmd::Persona { cmd } => dispatch_persona(c, cmd).await,
        Cmd::Search {
            project_id,
            query,
            limit,
        } => {
            c.get(&format!(
                "/api/v1/knowledge/search?project_id={}&q={}&limit={}",
                project_id,
                urlencoding(&query),
                limit
            ))
            .await
        }
        Cmd::Agents => c.get("/api/v1/agents").await,
        Cmd::Tests { cmd } => dispatch_tests(c, cmd).await,
        Cmd::Prompt { cmd } => dispatch_prompts(c, cmd).await,
        Cmd::Report { run_id, format } => {
            c.get(&format!(
                "/api/v1/runs/{}/report?format={}",
                run_id,
                urlencoding(&format)
            ))
            .await
        }
        Cmd::Eval { target, mode } => {
            if target.eq_ignore_ascii_case("bugzoo") {
                c.post("/api/v1/eval/bugzoo", &json!({ "mode": mode })).await
            } else {
                bail!("unknown eval target '{}'; supported targets: bugzoo", target);
            }
        }
        Cmd::Code {
            script,
            file,
            params,
            read_only,
        } => dispatch_code(c, script, file, params, read_only).await,
        Cmd::Chat { cmd } => dispatch_chat(c, cmd).await,
        Cmd::Sync { cmd } => dispatch_sync(c, cmd).await,
        Cmd::Integrations { cmd } => match cmd {
            IntegrationsCmd::List => c.get("/api/v1/integrations").await,
            IntegrationsCmd::Add {
                name,
                kind,
                platform,
            } => {
                c.post(
                    "/api/v1/integrations",
                    &json!({ "name": name, "kind": kind, "platform": platform }),
                )
                .await
            }
            IntegrationsCmd::Test => c.get("/api/v1/integrations").await,
        },
        Cmd::Connectors { cmd } => match cmd {
            ConnectorsCmd::List => c.get("/api/v1/connectors").await,
            ConnectorsCmd::Get { name } => Ok(json!({
                "connector": name,
                "listing": "https://marketplace.t3ratech.co.zw/package?slug=t3rnel-connectors",
                "status": "One plan covers T3rnel Power Testing and T3rnel Connectors. Sign in on that page to download it, or to buy a plan first."
            })),
        },
    }
}

async fn dispatch_vault(c: &Client, cmd: VaultCmd) -> Result<Value> {
    match cmd {
        VaultCmd::List => c.get("/api/v1/vault").await,
        VaultCmd::Set {
            name,
            secret,
            provider,
        } => {
            c.post(
                "/api/v1/vault",
                &json!({"name": name, "secret": secret, "provider": provider}),
            )
            .await
        }
        VaultCmd::Delete { name } => c.delete(&format!("/api/v1/vault/{}", name)).await,
    }
}

async fn dispatch_project(c: &Client, cmd: ProjectCmd) -> Result<Value> {
    match cmd {
        ProjectCmd::List => c.get("/api/v1/projects").await,
        ProjectCmd::Create { name, description } => {
            c.post(
                "/api/v1/projects",
                &json!({"name": name, "description": description}),
            )
            .await
        }
        ProjectCmd::Get { id } => c.get(&format!("/api/v1/projects/{}", id)).await,
        ProjectCmd::ScopeVerify {
            id,
            target_url,
            mode,
            expected_token,
        } => {
            c.post(
                &format!("/api/v1/projects/{}/scope/verify", id),
                &json!({
                    "target_url": target_url,
                    "mode": mode,
                    "expected_token": expected_token,
                }),
            )
            .await
        }
        ProjectCmd::Ratings { id, run_id } => {
            let q = run_id
                .map(|r| format!("?run_id={}", urlencoding(&r)))
                .unwrap_or_default();
            c.get(&format!("/api/v1/projects/{}/ratings{}", id, q)).await
        }
        ProjectCmd::PinBaseline { id, run_id } => {
            c.post(
                &format!("/api/v1/projects/{}/baseline", id),
                &json!({ "run_id": run_id }),
            )
            .await
        }
    }
}

async fn dispatch_surface(c: &Client, cmd: SurfaceCmd) -> Result<Value> {
    match cmd {
        SurfaceCmd::List { project_id } => {
            c.get(&format!("/api/v1/projects/{}/surfaces", project_id))
                .await
        }
        SurfaceCmd::Create {
            project_id,
            name,
            kind,
            base,
            package,
            driver,
            env,
        } => {
            c.post(
                &format!("/api/v1/projects/{}/surfaces", project_id),
                &json!({
                    "name": name,
                    "kind": kind,
                    "base": base,
                    "package": package,
                    "driver": driver,
                    "env": env,
                }),
            )
            .await
        }
        SurfaceCmd::Latest {
            project_id,
            surface,
        } => {
            c.get(&format!(
                "/api/v1/projects/{}/surfaces/{}/latest-summary",
                urlencoding(&project_id),
                urlencoding(&surface)
            ))
            .await
        }
    }
}

async fn dispatch_run(c: &Client, cmd: RunCmd) -> Result<Value> {
    match cmd {
        RunCmd::List { project_id } => {
            c.get(&format!("/api/v1/projects/{}/runs", project_id))
                .await
        }
        RunCmd::Create {
            project_id,
            name,
            max_cycles,
            auto_start,
        } => {
            c.post(
                &format!("/api/v1/projects/{}/runs", project_id),
                &json!({"name": name, "max_cycles": max_cycles, "auto_start": auto_start}),
            )
            .await
        }
        RunCmd::Get { id } => c.get(&format!("/api/v1/runs/{}", id)).await,
        RunCmd::Start { id } => c.post(&format!("/api/v1/runs/{}/start", id), &json!({})).await,
        RunCmd::Pause { id } => c.post(&format!("/api/v1/runs/{}/pause", id), &json!({})).await,
        RunCmd::Resume { id } => c.post(&format!("/api/v1/runs/{}/resume", id), &json!({})).await,
        RunCmd::Stop { id } => c.post(&format!("/api/v1/runs/{}/stop", id), &json!({})).await,
        RunCmd::KillAll => c.post("/api/v1/kill", &json!({})).await,
        RunCmd::State { id, state, cycle } => {
            c.post(
                &format!("/api/v1/runs/{}/state", id),
                &json!({"state": state, "cycle": cycle}),
            )
            .await
        }
        RunCmd::Events {
            id,
            limit,
            since_seq,
        } => {
            c.get(&format!(
                "/api/v1/runs/{}/events?limit={}&since_seq={}",
                id, limit, since_seq
            ))
            .await
        }
        RunCmd::Watch { id } => watch_run(c, &id).await,
        RunCmd::Steer {
            id,
            message,
            role,
            surface,
        } => {
            c.post(
                &format!("/api/v1/runs/{}/steer", urlencoding(&id)),
                &json!({
                    "message": message,
                    "role": role,
                    "surface_id": surface,
                    "issued_by": "cli-operator",
                }),
            )
            .await
        }
    }
}

async fn watch_run(c: &Client, id: &str) -> Result<Value> {
    let mut since = 0i64;
    loop {
        // Read the state first, so events written before the end are still printed.
        let row = c.get(&format!("/api/v1/runs/{}", id)).await?;
        let state = row["state"].as_str().or_else(|| row["run"]["state"].as_str()).context("the run has no state")?.to_string();
        let v = c
            .get(&format!(
                "/api/v1/runs/{}/events?since_seq={}&limit=200",
                id, since
            ))
            .await?;
        if let Some(events) = v.get("events").and_then(|e| e.as_array()) {
            for e in events {
                if let Some(seq) = e.get("seq").and_then(|s| s.as_i64()) {
                    since = seq.max(since);
                }
                println!("{}", serde_json::to_string(e)?);
            }
        }
        if crate::finish::ended(&state) {
            let found = crate::finish::findings(c, id).await?;
            let project = row["project_id"].as_str().or_else(|| row["run"]["project_id"].as_str()).context("the run has no project")?;
            eprintln!("{}", crate::finish::closing_words(&state, project, id, &found));
            return Ok(json!({"run_id": id, "state": state, "findings": found.len()}));
        }
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }
}

async fn dispatch_schedule(c: &Client, cmd: ScheduleCmd) -> Result<Value> {
    match cmd {
        ScheduleCmd::List { project_id } => {
            c.get(&format!("/api/v1/projects/{}/schedules", project_id))
                .await
        }
        ScheduleCmd::Create {
            project_id,
            name,
            cron,
            interval_secs,
            max_cycles,
            disabled,
        } => {
            c.post(
                &format!("/api/v1/projects/{}/schedules", project_id),
                &json!({
                    "name": name,
                    "cron_expr": cron,
                    "interval_secs": interval_secs,
                    "max_cycles": max_cycles,
                    "enabled": !disabled,
                }),
            )
            .await
        }
        ScheduleCmd::Pause { id } => {
            c.patch(&format!("/api/v1/schedules/{}", id), &json!({"enabled": false}))
                .await
        }
        ScheduleCmd::Resume { id } => {
            c.patch(&format!("/api/v1/schedules/{}", id), &json!({"enabled": true}))
                .await
        }
        ScheduleCmd::Delete { id } => c.delete(&format!("/api/v1/schedules/{}", id)).await,
    }
}

async fn dispatch_doc(c: &Client, cmd: DocCmd) -> Result<Value> {
    match cmd {
        DocCmd::Ingest {
            project_id,
            title,
            doc_type,
            version,
            source,
            file,
        } => {
            let body = read_file_or_stdin(&file).await?;
            c.post(
                &format!("/api/v1/projects/{}/documents", project_id),
                &json!({
                    "title": title,
                    "doc_type": doc_type,
                    "version": version,
                    "source_uri": source,
                    "body": body,
                }),
            )
            .await
        }
    }
}

async fn dispatch_findings(c: &Client, cmd: FindingsCmd) -> Result<Value> {
    match cmd {
        FindingsCmd::List {
            project_id,
            status,
            surface_id,
            run_id,
            severity,
        } => {
            let path = build_findings_path(
                &project_id,
                status.as_deref(),
                surface_id.as_deref(),
                run_id.as_deref(),
                severity.as_deref(),
            );
            c.get(&path).await
        }
        FindingsCmd::Get { id } => c.get(&format!("/api/v1/findings/{}", id)).await,
        FindingsCmd::Report { project_id, title, description, severity, step } => {
            c.post(
                &format!("/api/v1/projects/{project_id}/findings"),
                &json!({"title": title, "description": description, "severity": severity, "repro": step}),
            )
            .await
        }
        FindingsCmd::Note { id, note } => {
            c.post(&format!("/api/v1/findings/{id}/notes"), &json!({"note": note})).await
        }
        FindingsCmd::Set {
            id,
            status,
            severity,
            note,
        } => {
            c.patch(
                &format!("/api/v1/findings/{}", id),
                &json!({"status": status, "severity": severity, "note": note}),
            )
            .await
        }
        FindingsCmd::Waive {
            id,
            reason,
            waived_by,
        } => {
            c.post(
                &format!("/api/v1/findings/{}/waive", id),
                &json!({"reason": reason, "waived_by": waived_by}),
            )
            .await
        }
        FindingsCmd::Export { id, to } => {
            c.post(
                &format!("/api/v1/findings/{}/export", id),
                &json!({ "tracker": to }),
            )
            .await
        }
    }
}

async fn dispatch_claims(c: &Client, cmd: ClaimsCmd) -> Result<Value> {
    match cmd {
        ClaimsCmd::List {
            project_id,
            verdict,
            surface_id,
        } => {
            let path = build_claims_path(&project_id, verdict.as_deref(), surface_id.as_deref());
            c.get(&path).await
        }
        ClaimsCmd::Get { id } => c.get(&format!("/api/v1/claims/{}", id)).await,
        ClaimsCmd::Verdict {
            id,
            verdict,
            reason,
        } => {
            c.patch(
                &format!("/api/v1/claims/{}", id),
                &json!({"verdict": verdict, "reason": reason}),
            )
            .await
        }
    }
}

async fn dispatch_inbox(c: &Client, cmd: InboxCmd) -> Result<Value> {
    match cmd {
        InboxCmd::List => c.get("/api/v1/inbox").await,
        InboxCmd::Ask {
            project_id,
            question,
            run_id,
            blocking,
            option,
        } => {
            c.post(
                "/api/v1/inbox",
                &json!({
                    "project_id": project_id,
                    "question": question,
                    "run_id": run_id,
                    "blocking": blocking,
                    "options": option,
                }),
            )
            .await
        }
        InboxCmd::Answer { id, answer } => {
            c.post(
                &format!("/api/v1/inbox/{}/answer", id),
                &json!({"answer": answer}),
            )
            .await
        }
    }
}

async fn dispatch_journey(c: &Client, cmd: JourneyCmd) -> Result<Value> {
    match cmd {
        JourneyCmd::List { project_id } => {
            c.get(&format!("/api/v1/projects/{}/journeys", project_id))
                .await
        }
        JourneyCmd::Create { project_id, file } => {
            let v: Value = serde_json::from_str(&tokio::fs::read_to_string(&file).await?)?;
            c.post(&format!("/api/v1/projects/{}/journeys", project_id), &v)
                .await
        }
        JourneyCmd::Run { id, run_id } => {
            c.post(
                &format!("/api/v1/journeys/{}/run", id),
                &json!({ "run_id": run_id }),
            )
            .await
        }
    }
}

async fn dispatch_persona(c: &Client, cmd: PersonaCmd) -> Result<Value> {
    match cmd {
        PersonaCmd::List { project_id } => {
            c.get(&format!("/api/v1/projects/{}/personas", project_id))
                .await
        }
        PersonaCmd::Create {
            project_id,
            name,
            role,
            credential_ref,
            notes,
        } => {
            c.post(
                &format!("/api/v1/projects/{}/personas", project_id),
                &json!({
                    "name": name,
                    "role": role,
                    "credential_refs": credential_ref,
                    "notes": notes,
                }),
            )
            .await
        }
    }
}

async fn dispatch_tests(c: &Client, cmd: TestsCmd) -> Result<Value> {
    match cmd {
        TestsCmd::List { project_id } => {
            c.get(&format!("/api/v1/tests?project_id={}", project_id))
                .await
        }
        TestsCmd::Create {
            project_id,
            name,
            emitter,
            repo_path,
            rel_path,
        } => {
            c.post(
                "/api/v1/tests",
                &json!({
                    "project_id": project_id,
                    "name": name,
                    "emitter": emitter,
                    "repo_path": repo_path.unwrap_or_default(),
                    "rel_path": rel_path.unwrap_or_default(),
                }),
            )
            .await
        }
        TestsCmd::Sabotage { id, project_id } => {
            c.post(
                &format!("/api/v1/tests/{}/sabotage", id),
                &json!({ "project_id": project_id }),
            )
            .await
        }
    }
}

async fn dispatch_prompts(c: &Client, cmd: PromptCmd) -> Result<Value> {
    match cmd {
        PromptCmd::List { subject } => {
            let q = subject
                .map(|s| format!("?subject={}", urlencoding(&s)))
                .unwrap_or_default();
            c.get(&format!("/api/v1/prompts{}", q)).await
        }
        PromptCmd::Active => c.get("/api/v1/prompts/active").await,
        PromptCmd::Propose {
            subject,
            file,
            proposed_by,
        } => {
            let body = read_file_or_stdin(&file).await?;
            c.post(
                "/api/v1/prompts/proposals",
                &json!({
                    "subject": subject,
                    "body": body,
                    "proposed_by": proposed_by,
                }),
            )
            .await
        }
        PromptCmd::Approve { id, decided_by } => {
            c.post(
                &format!("/api/v1/prompts/{}/approve", id),
                &json!({ "decided_by": decided_by }),
            )
            .await
        }
        PromptCmd::Reject { id, decided_by } => {
            c.post(
                &format!("/api/v1/prompts/{}/reject", id),
                &json!({ "decided_by": decided_by }),
            )
            .await
        }
    }
}

pub(crate) async fn read_file_or_stdin(file: &str) -> Result<String> {
    if file == "-" {
        let mut s = String::new();
        tokio::io::AsyncReadExt::read_to_string(&mut tokio::io::stdin(), &mut s).await?;
        Ok(s)
    } else {
        tokio::fs::read_to_string(file)
            .await
            .with_context(|| format!("read {}", file))
    }
}

pub(crate) fn urlencoding(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "-._~".contains(c) {
                c.to_string()
            } else {
                format!("%{:02X}", c as u32)
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{resolve_cli_token, Cli};
    use clap::Parser;

    #[test]
    fn parses_new_baseline_and_schedule_commands() {
        let cli = Cli::try_parse_from([
            "t3pt",
            "project",
            "pin-baseline",
            "p1",
            "--run-id",
            "r1",
        ])
        .expect("parse pin-baseline");
        assert!(matches!(
            cli.cmd,
            Cmd::Project {
                cmd: ProjectCmd::PinBaseline { .. }
            }
        ));

        let sched = Cli::try_parse_from([
            "t3pt",
            "schedule",
            "create",
            "p1",
            "nightly",
            "--interval-secs",
            "3600",
        ])
        .expect("parse schedule create");
        assert!(matches!(
            sched.cmd,
            Cmd::Schedule {
                cmd: ScheduleCmd::Create { .. }
            }
        ));

        let rep = Cli::try_parse_from(["t3pt", "report", "r1", "--format", "sarif"])
            .expect("parse report sarif");
        assert!(matches!(rep.cmd, Cmd::Report { .. }));
    }

    #[test]
    fn resolves_explicit_token_over_session_file() {
        assert_eq!(
            resolve_cli_token(Some("explicit-tok".into())),
            Some("explicit-tok".into())
        );
    }

    #[test]
    fn percent_encodes_reserved_query_characters() {
        assert_eq!(urlencoding("a b/c?d=1"), "a%20b%2Fc%3Fd%3D1");
        assert_eq!(urlencoding("safe_name-1.0~x"), "safe_name-1.0~x");
    }
}
