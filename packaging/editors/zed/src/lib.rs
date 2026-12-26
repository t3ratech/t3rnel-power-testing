//! Gives Zed's agent the tools of `t3pt-mcp`, which talks to the user's own engine.

use zed_extension_api::{
    self as zed, serde_json, settings::ContextServerSettings, Architecture, ContextServerConfiguration, ContextServerId,
    DownloadedFileType, Os, Result,
};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const DEFAULT_ADDRESS: &str = "http://127.0.0.1:8080";

#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct Settings {
    api_url: Option<String>,
    token: Option<String>,
    /// A `t3pt-mcp` that is already on this computer.
    path: Option<String>,
}

struct PowerTesting;

/// The folder a release archive unpacks to.
fn release_name(os: Os, arch: Architecture) -> Result<String> {
    let arch = match (os, arch) {
        (Os::Linux, Architecture::X8664) => "x86_64",
        (Os::Linux, Architecture::Aarch64) => "aarch64",
        _ => return Err("There is a ready program for Linux only. Build t3pt-mcp from source and set `path` to it.".into()),
    };
    Ok(format!("t3pt-{VERSION}-{arch}-unknown-linux-gnu"))
}

fn installed_program() -> Result<String> {
    let (os, arch) = zed::current_platform();
    let name = release_name(os, arch)?;
    let program = format!("{name}/bin/t3pt-mcp");
    if !std::fs::metadata(&program).is_ok_and(|m| m.is_file()) {
        let url = format!("https://github.com/t3ratech/t3rnel-power-testing/releases/download/v{VERSION}/{name}.tar.gz");
        zed::download_file(&url, ".", DownloadedFileType::GzipTar)?;
        zed::make_file_executable(&program)?;
    }
    let here = std::env::current_dir().map_err(|e| e.to_string())?;
    Ok(here.join(program).to_string_lossy().into_owned())
}

impl zed::Extension for PowerTesting {
    fn new() -> Self {
        Self
    }

    fn context_server_command(&mut self, id: &ContextServerId, project: &zed::Project) -> Result<zed::Command> {
        let settings: Settings = match ContextServerSettings::for_project(id.as_ref(), project)?.settings {
            Some(value) => serde_json::from_value(value).map_err(|e| format!("The settings are not valid: {e}"))?,
            None => Settings::default(),
        };
        let mut env = vec![("T3PT_API".to_string(), settings.api_url.unwrap_or_else(|| DEFAULT_ADDRESS.into()))];
        if let Some(token) = settings.token.filter(|t| !t.is_empty()) {
            env.push(("T3PT_TOKEN".to_string(), token));
        }
        let command = match settings.path.filter(|p| !p.is_empty()) {
            Some(path) => path,
            None => installed_program()?,
        };
        Ok(zed::Command { command, args: vec![], env })
    }

    fn context_server_configuration(&mut self, _: &ContextServerId, _: &zed::Project) -> Result<Option<ContextServerConfiguration>> {
        Ok(Some(ContextServerConfiguration {
            installation_instructions: include_str!("../instructions.md").into(),
            settings_schema: include_str!("../settings.schema.json").into(),
            default_settings: include_str!("../settings.default.json").into(),
        }))
    }
}

zed::register_extension!(PowerTesting);
