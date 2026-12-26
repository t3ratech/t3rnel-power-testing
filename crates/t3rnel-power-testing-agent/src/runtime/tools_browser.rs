//! Browser/UI driver tool execution handlers.

use super::{opt_ref, req_ref, req_str, RuntimeExecutor};
use crate::tools::names;
use serde_json::{json, Value};
use t3rnel_power_testing_gateway::{DriverAction, ScrollDir};

impl RuntimeExecutor {
    pub(crate) async fn try_execute_browser(
        &self,
        tool: &str,
        args: &Value,
    ) -> Option<Result<Value, String>> {
        let res = match tool {
            names::NAV => match req_str(args, "url") {
                Ok(url) => self.act_simple(args, DriverAction::Navigate { url }).await,
                Err(e) => Err(e),
            },
            names::SNAPSHOT | names::OBSERVE => self.exec_snapshot(args).await,
            names::SCREENSHOT => self.exec_screenshot(args).await,
            names::CLICK => self.exec_click(args).await,
            names::FILL => match (req_ref(args), req_str(args, "value")) {
                (Ok(reference), Ok(value)) => {
                    self.act_simple(args, DriverAction::Fill { reference, value })
                        .await
                }
                (Err(e), _) | (_, Err(e)) => Err(e),
            },
            names::TYPE => match req_str(args, "text") {
                Ok(text) => {
                    self.act_simple(
                        args,
                        DriverAction::Type {
                            reference: opt_ref(args),
                            text,
                        },
                    )
                    .await
                }
                Err(e) => Err(e),
            },
            names::SELECT => match (req_ref(args), req_str(args, "value")) {
                (Ok(reference), Ok(value)) => {
                    self.act_simple(args, DriverAction::Select { reference, value })
                        .await
                }
                (Err(e), _) | (_, Err(e)) => Err(e),
            },
            names::PRESS => match req_str(args, "key") {
                Ok(key) => self.act_simple(args, DriverAction::Press { key }).await,
                Err(e) => Err(e),
            },
            names::SCROLL => self.exec_scroll(args).await,
            names::WAIT_FOR => match req_str(args, "description") {
                Ok(description) => {
                    let timeout_ms = args
                        .get("timeout_ms")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(10_000);
                    self.act_simple(
                        args,
                        DriverAction::WaitFor {
                            description,
                            timeout_ms,
                        },
                    )
                    .await
                }
                Err(e) => Err(e),
            },
            names::EVALUATE => match req_str(args, "script") {
                Ok(script) => {
                    self.act_simple(args, DriverAction::Evaluate { script })
                        .await
                }
                Err(e) => Err(e),
            },
            names::VAULT_LOGIN => match req_str(args, "entry") {
                Ok(entry) => {
                    let surface = args.get("surface").and_then(|v| v.as_str());
                    self.execute_vault_login(&entry, surface).await
                }
                Err(e) => Err(e),
            },
            _ => return None,
        };
        Some(res)
    }

    async fn exec_snapshot(&self, args: &Value) -> Result<Value, String> {
        let surface = args.get("surface").and_then(|v| v.as_str());
        let persona = args.get("persona").and_then(|v| v.as_str());
        let (sid, drv) = self.driver_for(surface).await?;
        let snap = drv.snapshot(self.deps.agent).await.map_err(|e| e.to_string())?;
        let obs_id = self.record_observation(sid, &snap, persona).await.ok();
        let mut v = serde_json::to_value(&snap).map_err(|e| e.to_string())?;
        if let (Some(id), Some(obj)) = (obs_id, v.as_object_mut()) {
            obj.insert("observation_id".into(), json!(id));
        }
        Ok(v)
    }

    async fn exec_screenshot(&self, args: &Value) -> Result<Value, String> {
        let surface = args.get("surface").and_then(|v| v.as_str());
        let (_, drv) = self.driver_for(surface).await?;
        let r = drv
            .act(self.deps.agent, DriverAction::Screenshot)
            .await
            .map_err(|e| e.to_string())?;
        if let Some(png) = &r.screenshot_png {
            let aref = match self.deps.store.artefacts().put(png, "image/png") {
                Ok(r_ref) => {
                    json!({"sha512": r_ref.sha512, "mime": "image/png", "bytes": r_ref.bytes})
                }
                Err(e) => json!({"error": e.to_string()}),
            };
            Ok(json!({"screenshot": aref, "ok": r.ok}))
        } else {
            serde_json::to_value(&r).map_err(|e| e.to_string())
        }
    }

    async fn exec_click(&self, args: &Value) -> Result<Value, String> {
        let text = args.get("text").and_then(|v| v.as_str());
        let action = match text {
            Some(t) if !t.trim().is_empty() => DriverAction::ClickText {
                text: t.to_string(),
            },
            _ => DriverAction::Click {
                reference: req_ref(args)?,
            },
        };
        self.act_simple(args, action).await
    }

    async fn exec_scroll(&self, args: &Value) -> Result<Value, String> {
        let dir = match args
            .get("direction")
            .and_then(|v| v.as_str())
            .unwrap_or("down")
        {
            "up" => ScrollDir::Up,
            "left" => ScrollDir::Left,
            "right" => ScrollDir::Right,
            _ => ScrollDir::Down,
        };
        let action = DriverAction::Scroll {
            direction: dir,
            amount: args.get("amount").and_then(|v| v.as_u64()).map(|n| n as u32),
        };
        self.act_simple(args, action).await
    }

    async fn execute_vault_login(&self, entry: &str, surface: Option<&str>) -> Result<Value, String> {
        let (_sid, drv) = self.driver_for(surface).await?;
        drv.vault_login(self.deps.agent, entry)
            .await
            .map_err(|e| e.to_string())
    }
}
