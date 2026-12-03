//! The sessions a draft's agent starts on, for every way a draft is created
//! or moved to another agent: a handoff, a file opened for editing, a blank
//! or sample draft, and switching agents.

use std::path::{Path, PathBuf};

use anyhow::Result;
use claude_convert::ModelSelection;
use draftmux_pi_rpc::ModelOverride;
use draftmux_settings::Resolved;
use draftmux_storage::{AgySession, Backend, ClaudeSession, DraftSettings, PiSession};

use crate::source;

/// The agent a new, empty session runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentKind {
    Pi,
    Claude,
    Agy,
}

/// The draft settings `resolved` gives a new session, on pi when `on_pi`.
/// The selection model is pi's; the other agents keep their own.
pub fn draft_settings(resolved: &Resolved, on_pi: bool) -> DraftSettings {
    let mut settings = resolved.draft_settings();
    if !on_pi {
        settings.selection_model = None;
    }
    settings
}

/// A new Claude Code session, created when it first runs, on the models
/// `resolved` gives it, with `CLAUDE_CONFIG_DIR` set to `config_dir`.
pub fn claude(resolved: &Resolved, config_dir: Option<PathBuf>) -> ClaudeSession {
    ClaudeSession {
        session_id: uuid::Uuid::new_v4(),
        transcript: None,
        config_dir,
        fork: None,
        model: resolved.claude_drafting_model.value.model().cloned(),
        effort: None,
        selection_model: resolved.claude_selection_model.value.model().cloned(),
    }
}

/// `CLAUDE_CONFIG_DIR` for a Claude Code session forked from `source`: the
/// directory Claude Code wrote the source under (`<dir>/projects/<project>/`),
/// else the `caller`'s own, so the session's transcript goes where the
/// source's did. None for `~/.claude`, which Claude Code uses when it is
/// unset; a login kept in the keychain is only found with it unset.
pub fn claude_config_dir(
    source: Option<&Path>,
    home: &Path,
    caller: Option<&Path>,
) -> Option<PathBuf> {
    let written_under = source
        .and_then(Path::parent)
        .and_then(Path::parent)
        .filter(|projects| projects.file_name() == Some("projects".as_ref()))
        .and_then(Path::parent)
        .map(Path::to_path_buf);
    let dir = written_under.or_else(|| {
        caller
            .filter(|dir| dir.is_absolute())
            .map(Path::to_path_buf)
    })?;
    (dir != home.join(".claude")).then_some(dir)
}

/// A new pi session in `cwd` with no messages, in the profile `agent_dir`,
/// written into `session_dir`. It continues on `model`; without one the
/// session names no model and pi uses the profile's default.
pub fn pi_empty(
    cwd: &Path,
    session_dir: &Path,
    agent_dir: PathBuf,
    model: Option<ModelOverride>,
) -> Result<Backend> {
    let selection = model.map_or_else(ModelSelection::default, model_selection);
    let file = claude_convert::empty(cwd, &selection).write_into(session_dir)?;
    Ok(Backend::Pi(PiSession {
        agent_dir,
        session_file: Some(file),
    }))
}

/// `model` as the model a new pi session continues on.
pub fn model_selection(model: ModelOverride) -> ModelSelection {
    ModelSelection {
        model: Some(claude_convert::Model {
            provider: model.provider,
            id: model.model_id,
        }),
        thinking_level: Some(model.thinking.as_str().to_owned()),
    }
}

/// A new, empty session on `kind` in `cwd`, with the settings `resolved`
/// for it. A pi session's file is written into `session_dir`; a Claude Code
/// session is created when it first runs. `claude_config_dir` is the
/// caller's `CLAUDE_CONFIG_DIR`.
pub fn empty(
    kind: AgentKind,
    cwd: &Path,
    session_dir: &Path,
    resolved: &Resolved,
    home: &Path,
    claude_config_dir: Option<&Path>,
) -> Result<Backend> {
    match kind {
        AgentKind::Agy => Ok(Backend::Agy(AgySession::default())),
        AgentKind::Claude => {
            let config_dir = self::claude_config_dir(None, home, claude_config_dir);
            Ok(Backend::Claude(claude(resolved, config_dir)))
        }
        AgentKind::Pi => {
            let agent_dir = source::settings_profile(resolved.profile.value.as_deref(), home);
            pi_empty(cwd, session_dir, agent_dir, resolved.model_override())
        }
    }
}
