//! Artemis Android MCP driver paired with deterministic ADB verification.

use crate::adb::AdbDriver;
use crate::mcp::{McpClient, McpTool};
use crate::traits::*;
use async_trait::async_trait;
use serde_json::{json, Value};

pub const ARTEMIS_MCP_PKG: &str = "@t3ratech/artemis-mcp@0.1.0";

pub struct ArtemisDriver {
    adb: AdbDriver,
    mcp: Option<McpClient>,
    tools: Vec<McpTool>,
    command: Vec<String>,
}

impl ArtemisDriver {
    pub fn new() -> Self {
        let command = if let Ok(bin) = which::which("artemis-mcp") {
            vec![bin.to_string_lossy().into_owned()]
        } else {
            vec![
                "npx".into(),
                "--no-install".into(),
                ARTEMIS_MCP_PKG.into(),
            ]
        };
        Self {
            adb: AdbDriver::new(),
            mcp: None,
            tools: vec![],
            command,
        }
    }

    pub fn with_command(mut self, command: Vec<String>) -> Self {
        if !command.is_empty() {
            self.command = command;
        }
        self
    }

    pub fn with_serial(mut self, serial: Option<String>) -> Self {
        self.adb = AdbDriver::with_serial(serial);
        self
    }

    fn has_tool(&self, name: &str) -> bool {
        self.tools.iter().any(|t| t.name == name)
    }

    /// Runs a natural-language goal via Artemis `mobile_run_task` then verifies state with ADB.
    pub async fn run_goal(&mut self, goal: &str, max_steps: u32) -> Result<ActResult, DriverError> {
        let client = self
            .mcp
            .as_ref()
            .ok_or_else(|| DriverError::Unavailable("Artemis MCP not connected".into()))?;
        let res = client
            .call_tool(
                "mobile_run_task",
                json!({
                    "goal": goal,
                    "max_steps": max_steps
                }),
            )
            .await
            .map_err(DriverError::from)?;
        res.require_ok()
            .map_err(|e| DriverError::Tool(e.to_string()))?;

        let verified_snap = self.adb.snapshot().await.ok();
        Ok(ActResult {
            ok: true,
            error: None,
            snapshot: verified_snap,
            screenshot_png: None,
            notes: vec![res.text],
        })
    }
}

impl Default for ArtemisDriver {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl SurfaceDriver for ArtemisDriver {
    fn name(&self) -> &'static str {
        "artemis-adb"
    }

    async fn capabilities(&self) -> Capabilities {
        let mut c = self.adb.capabilities().await;
        c.extra_tools
            .extend(self.tools.iter().map(|t| t.name.clone()));
        c
    }

    async fn open(&mut self, session: SessionSpec) -> Result<(), DriverError> {
        self.adb.open(session.clone()).await?;
        if let Some((program, args)) = self.command.split_first() {
            let arg_refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
            let env: Vec<(String, String)> = session
                .env
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            if let Ok(client) = McpClient::spawn(program, &arg_refs, &env).await {
                if let Ok(tools) = client.list_tools().await {
                    self.tools = tools;
                }
                if self.has_tool("mobile_get_device_state") {
                    let _ = client
                        .call_tool("mobile_get_device_state", Value::Object(Default::default()))
                        .await;
                }
                self.mcp = Some(client);
            }
        }
        Ok(())
    }

    async fn snapshot(&mut self) -> Result<Snapshot, DriverError> {
        // Always produce the deterministic ADB snapshot as verification truth.
        self.adb.snapshot().await
    }

    async fn act(&mut self, action: DriverAction) -> Result<ActResult, DriverError> {
        // Route unambiguous deterministic actions straight to ADB first.
        match &action {
            DriverAction::ClickText { text } => {
                match self.adb.act(action.clone()).await {
                    Ok(r) => return Ok(r),
                    Err(adb_err) => {
                        if self.mcp.is_some() && self.has_tool("mobile_run_task") {
                            return self
                                .run_goal(&format!("Tap on the element matching '{}'", text), 5)
                                .await;
                        }
                        return Err(adb_err);
                    }
                }
            }
            DriverAction::WaitFor { description, .. } => {
                match self.adb.act(action.clone()).await {
                    Ok(r) => return Ok(r),
                    Err(adb_err) => {
                        if self.mcp.is_some() && self.has_tool("mobile_get_device_state") {
                            if let Some(client) = &self.mcp {
                                if let Ok(state) = client
                                    .call_tool("mobile_get_device_state", json!({}))
                                    .await
                                {
                                    if state.text.contains(description) {
                                        return Ok(ActResult {
                                            ok: true,
                                            error: None,
                                            snapshot: self.adb.snapshot().await.ok(),
                                            screenshot_png: None,
                                            notes: vec![state.text],
                                        });
                                    }
                                }
                            }
                        }
                        return Err(adb_err);
                    }
                }
            }
            _ => self.adb.act(action).await,
        }
    }

    async fn close(&mut self) -> Result<(), DriverError> {
        if let Some(c) = self.mcp.take() {
            c.shutdown().await;
        }
        self.adb.close().await
    }
}
