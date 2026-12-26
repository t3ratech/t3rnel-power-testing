//! Extended CLI commands: sandboxed CodeMode, operator chat/steering, cloud sync, and filtered queries.

use crate::commands::{read_file_or_stdin, urlencoding, Client};
use crate::{ChatCmd, SyncCmd};
use anyhow::{bail, Result};
use serde_json::{json, Value};

pub(crate) async fn dispatch_code(
    c: &Client,
    script: Option<String>,
    file: Option<String>,
    params: Option<String>,
    read_only: bool,
) -> Result<Value> {
    let source = match (script, file) {
        (Some(s), _) => s,
        (None, Some(path)) => read_file_or_stdin(&path).await?,
        (None, None) => bail!("provide either --script <inline> or --file <path>"),
    };
    let parsed_params: Value = match params {
        Some(raw) if !raw.trim().is_empty() => serde_json::from_str(&raw)?,
        _ => json!({}),
    };
    c.post(
        "/api/v1/codemode/exec",
        &json!({
            "script": source,
            "params": parsed_params,
            "read_only": read_only,
        }),
    )
    .await
}

pub(crate) async fn dispatch_chat(c: &Client, cmd: ChatCmd) -> Result<Value> {
    match cmd {
        ChatCmd::Threads { project_id } => {
            let q = project_id
                .map(|p| format!("?project_id={}", urlencoding(&p)))
                .unwrap_or_default();
            c.get(&format!("/api/v1/chat/threads{}", q)).await
        }
        ChatCmd::Send {
            message,
            thread_id,
            project_id,
            run_id,
            role,
        } => {
            let tid = match thread_id {
                Some(id) if !id.trim().is_empty() => id,
                _ => {
                    let created = c
                        .post(
                            "/api/v1/chat/threads",
                            &json!({
                                "project_id": project_id,
                                "run_id": run_id,
                                "title": "CLI operator session",
                            }),
                        )
                        .await?;
                    created
                        .get("id")
                        .and_then(Value::as_str)
                        .map(String::from)
                        .ok_or_else(|| anyhow::anyhow!("missing thread id in response"))?
                }
            };
            c.post(
                &format!("/api/v1/chat/threads/{}/messages", urlencoding(&tid)),
                &json!({
                    "body": message,
                    "role_target": role,
                    "project_id": project_id,
                    "run_id": run_id,
                }),
            )
            .await
        }
    }
}

pub(crate) async fn dispatch_sync(c: &Client, cmd: SyncCmd) -> Result<Value> {
    match cmd {
        SyncCmd::Status { project_id } => {
            let q = project_id
                .map(|p| format!("?project_id={}", urlencoding(&p)))
                .unwrap_or_default();
            c.get(&format!("/api/v1/sync/status{}", q)).await
        }
        SyncCmd::Push {
            project_id,
            cloud_project_id,
            stack_tag,
        } => {
            c.post(
                "/api/v1/sync/push",
                &json!({
                    "project_id": project_id,
                    "cloud_project_id": cloud_project_id,
                    "stack_tag": stack_tag,
                }),
            )
            .await
        }
        SyncCmd::Pull {
            project_id,
            cloud_project_id,
            stack_tag,
            limit,
        } => {
            c.post(
                "/api/v1/sync/pull",
                &json!({
                    "project_id": project_id,
                    "cloud_project_id": cloud_project_id,
                    "stack_tag": stack_tag,
                    "limit": limit,
                }),
            )
            .await
        }
        SyncCmd::Delete { project_id, stack_tag, id, .. } => {
            c.post(
                "/api/v1/sync/delete",
                &json!({ "project_id": project_id, "filter": sync_delete_filter(stack_tag, id) }),
            )
            .await
        }
    }
}

/// The parser has made sure that exactly one of all, stack and item was named.
fn sync_delete_filter(stack_tag: Option<String>, id: Option<String>) -> Value {
    match (id, stack_tag) {
        (Some(id), _) => json!({ "kind": "item", "id": id }),
        (None, Some(tag)) => json!({ "kind": "stack", "stack_tag": tag }),
        (None, None) => json!({ "kind": "project" }),
    }
}

pub(crate) fn build_findings_path(
    project_id: &str,
    status: Option<&str>,
    surface_id: Option<&str>,
    run_id: Option<&str>,
    severity: Option<&str>,
) -> String {
    let mut qs = Vec::new();
    for (k, opt) in [
        ("status", status),
        ("surface_id", surface_id),
        ("run_id", run_id),
        ("severity", severity),
    ] {
        if let Some(v) = opt.map(str::trim).filter(|s| !s.is_empty()) {
            qs.push(format!("{}={}", k, urlencoding(v)));
        }
    }
    let suffix = if qs.is_empty() {
        String::new()
    } else {
        format!("?{}", qs.join("&"))
    };
    format!(
        "/api/v1/projects/{}/findings{}",
        urlencoding(project_id),
        suffix
    )
}

pub(crate) fn build_claims_path(
    project_id: &str,
    verdict: Option<&str>,
    surface_id: Option<&str>,
) -> String {
    let mut qs = Vec::new();
    for (k, opt) in [("verdict", verdict), ("surface_id", surface_id)] {
        if let Some(v) = opt.map(str::trim).filter(|s| !s.is_empty()) {
            qs.push(format!("{}={}", k, urlencoding(v)));
        }
    }
    let suffix = if qs.is_empty() {
        String::new()
    } else {
        format!("?{}", qs.join("&"))
    };
    format!(
        "/api/v1/projects/{}/claims{}",
        urlencoding(project_id),
        suffix
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ClaimsCmd, Cli, Cmd, FindingsCmd, RunCmd, SurfaceCmd};
    use clap::Parser;

    #[test]
    fn parses_surface_latest_steer_code_chat_and_sync_commands() {
        let surf = Cli::try_parse_from(["t3pt", "surface", "latest", "p1", "web-provider"])
            .expect("parse surface latest");
        assert!(matches!(
            surf.cmd,
            Cmd::Surface {
                cmd: SurfaceCmd::Latest { .. }
            }
        ));

        let steer = Cli::try_parse_from([
            "t3pt",
            "run",
            "steer",
            "r1",
            "focus on auth flow",
            "--role",
            "actor",
            "--surface",
            "web-provider",
        ])
        .expect("parse run steer");
        assert!(matches!(
            steer.cmd,
            Cmd::Run {
                cmd: RunCmd::Steer { .. }
            }
        ));

        let code = Cli::try_parse_from([
            "t3pt",
            "code",
            "--script",
            "return await t3pt.health({});",
            "--read-only",
        ])
        .expect("parse code");
        assert!(matches!(code.cmd, Cmd::Code { read_only: true, .. }));

        let chat = Cli::try_parse_from([
            "t3pt",
            "chat",
            "send",
            "check oauth callback",
            "--run-id",
            "r1",
        ])
        .expect("parse chat send");
        assert!(matches!(
            chat.cmd,
            Cmd::Chat {
                cmd: ChatCmd::Send { .. }
            }
        ));

        let sync = Cli::try_parse_from([
            "t3pt",
            "sync",
            "push",
            "p1",
            "--stack-tag",
            "web-provider",
        ])
        .expect("parse sync push");
        assert!(matches!(
            sync.cmd,
            Cmd::Sync {
                cmd: SyncCmd::Push { .. }
            }
        ));

        let fl = Cli::try_parse_from([
            "t3pt",
            "findings",
            "list",
            "p1",
            "--surface-id",
            "web-provider",
            "--severity",
            "critical",
        ])
        .expect("parse filtered findings");
        assert!(matches!(
            fl.cmd,
            Cmd::Findings {
                cmd: FindingsCmd::List { .. }
            }
        ));

        let cl = Cli::try_parse_from([
            "t3pt",
            "claims",
            "list",
            "p1",
            "--surface-id",
            "web-provider",
        ])
        .expect("parse filtered claims");
        assert!(matches!(
            cl.cmd,
            Cmd::Claims {
                cmd: ClaimsCmd::List { .. }
            }
        ));
    }

    #[test]
    fn builds_filtered_paths_and_delete_filters() {
        let fp = build_findings_path("p1", Some("open"), Some("web provider"), None, Some("high"));
        assert_eq!(
            fp,
            "/api/v1/projects/p1/findings?status=open&surface_id=web%20provider&severity=high"
        );
        let cp = build_claims_path("p1", Some("fail"), Some("api"));
        assert_eq!(
            cp,
            "/api/v1/projects/p1/claims?verdict=fail&surface_id=api"
        );
        assert_eq!(
            sync_delete_filter(Some("flutter".into()), None),
            json!({ "kind": "stack", "stack_tag": "flutter" })
        );
        assert_eq!(
            sync_delete_filter(None, None),
            json!({ "kind": "project" })
        );
        assert_eq!(
            sync_delete_filter(None, Some("finding-1".into())),
            json!({ "kind": "item", "id": "finding-1" })
        );
        let delete = |args: &[&str]| Cli::try_parse_from([&["t3pt", "sync", "delete", "p1"], args].concat()).is_ok();
        assert!(delete(&["--all"]) && delete(&["--stack-tag", "web"]));
        assert!(!delete(&[]) && !delete(&["--all", "--id", "x"]), "say exactly what to delete");
    }
}
