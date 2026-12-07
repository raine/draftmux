//! The models Claude Code offers, as its `initialize` response lists them.
//!
//! A `claude -p` process in stream-json mode answers `initialize` before it
//! reads a prompt, so the request is sent alone and the process is stopped
//! once it has answered. No tools, settings or MCP servers are loaded beyond
//! the user settings that log it in, and no session is saved.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use draftmux_process::Lines;
use serde_json::{Value, json};

use crate::launch::{apply_login, clean_command, home};
use crate::protocol::{Init, ModelInfo, control_request};

/// The longest stdout line read; `initialize` also lists the commands and
/// skills, which can run to hundreds of kilobytes.
const MAX_LINE: usize = 16 << 20;
/// Ends the read once `initialize` is answered.
const ANSWERED: &str = "answered";

/// The models `program` offers, run in `cwd` with the variables of `env` a
/// `claude` process gets, logged in from `config_dir`, else `~/.claude`.
/// The error is a message for the user.
pub fn models(
    program: &Path,
    env: &[(OsString, OsString)],
    config_dir: Option<&Path>,
    cwd: &Path,
    timeout: Duration,
) -> Result<Vec<ModelInfo>, String> {
    let mut command = clean_command(program, env);
    command
        .args([
            "-p",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            "--strict-mcp-config",
            "--setting-sources",
            "",
            "--tools",
            "",
            "--no-session-persistence",
        ])
        .current_dir(cwd);
    let config_dir: PathBuf = match config_dir {
        Some(dir) => {
            command.env("CLAUDE_CONFIG_DIR", dir);
            dir.to_owned()
        }
        None => home(env.iter()).join(".claude"),
    };
    apply_login(&mut command, &config_dir);
    let input = control_request("models", json!({"subtype": "initialize"}));
    let mut lines = Lines::new(MAX_LINE);
    let mut init = None;
    let result = draftmux_process::run_streaming(
        "Claude Code",
        command,
        Some(&input),
        timeout,
        None,
        |chunk| {
            lines.feed(
                chunk,
                || "Claude Code printed a line too long to read".to_owned(),
                |line| {
                    let Ok(frame) = serde_json::from_slice::<Value>(line) else {
                        return Ok(());
                    };
                    let response = &frame["response"];
                    if frame["type"] != "control_response" || response["request_id"] != "models" {
                        return Ok(());
                    }
                    if response["subtype"] != "success" {
                        let error = response["error"].as_str().unwrap_or("no reason given");
                        return Err(format!("Claude Code refused initialize: {error}"));
                    }
                    init = Some(Init::parse(&response["response"]));
                    Err(ANSWERED.to_owned())
                },
            )
        },
    );
    match (init, result) {
        (Some(init), _) => Ok(init.models),
        (None, Err(err)) => Err(err),
        (None, Ok(())) => Err("Claude Code exited without listing its models".into()),
    }
}
