//! `draftmux models`: the models a draft can run on, as `open --model`
//! takes them, with the thinking levels `open --thinking` takes for each.
//!
//! Each agent is asked for its own list: pi lists the profile's models,
//! Claude Code and opencode their catalogs, and Antigravity the values of a
//! new session's model option, in a session deleted afterwards.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use draftmux_pi_rpc::ThinkingLevel;
use draftmux_settings::DraftBackend;
use draftmux_storage::SourceKind;
use serde::Serialize;

use crate::open::{BackendArg, Opencode, load_settings, pi_program};
use crate::source;

/// How long an agent gets to list its models.
const TIMEOUT: Duration = Duration::from_secs(60);

/// List the models a draft can run on, for `open --model`.
#[derive(clap::Args, Debug)]
pub struct Args {
    /// Agent whose models to list. Defaults to the agent `open` puts a
    /// draft from the calling session on, as Draftmux's settings give the
    /// current directory.
    #[arg(long, value_enum)]
    backend: Option<BackendArg>,
    /// pi profile whose models to list. Defaults to the calling pi
    /// session's profile, else the profile Draftmux's settings give the
    /// current directory, else ~/.pi/agent.
    #[arg(long, value_name = "DIR")]
    pi_agent_dir: Option<PathBuf>,
    /// Print the models as a JSON array.
    #[arg(long)]
    json: bool,
}

/// A model as `open --model` takes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct Row {
    model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    /// What `open --thinking` takes with it; empty when the agent doesn't
    /// say.
    thinking: Vec<String>,
}

pub fn main(args: Args) -> Result<()> {
    let cwd = std::env::current_dir().context("reading the current directory")?;
    let home = std::env::home_dir().context("no home directory")?;
    let resolved = load_settings().resolve(&cwd, &home);
    let var = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    let backend = match args.backend {
        Some(backend) => backend,
        None => {
            let backend = default_backend(caller(var), resolved.backend.value);
            eprintln!(
                "draftmux: {} models; pass --backend for another agent's",
                product(backend)
            );
            backend
        }
    };
    let rows = match backend {
        BackendArg::Codex => {
            let env = shell_env::ShellEnv::capture();
            let session = draftmux_storage::CodexSession {
                home: var("CODEX_HOME").map(PathBuf::from),
                ..Default::default()
            };
            let command =
                crate::chat::codex_command(&env, &cwd, &session).map_err(anyhow::Error::msg)?;
            draftmux_codex_rpc::models(command)
                .map_err(anyhow::Error::msg)?
                .into_iter()
                .map(|m| Row {
                    model: m.id,
                    name: m.name,
                    thinking: m.levels,
                })
                .collect()
        }
        BackendArg::Pi => {
            let flag = args.pi_agent_dir.or_else(|| {
                var("PI_SESSION_ID")
                    .and(var("PI_CODING_AGENT_DIR"))
                    .map(PathBuf::from)
            });
            let profile = source::resolve_profile(
                flag.as_deref(),
                Path::new(""),
                SourceKind::Claude,
                resolved.profile.value.as_deref(),
                &home,
            )?;
            let pi = std::process::Command::new(pi_program());
            let models = draftmux_pi_profiles::list_models(pi, &profile, &cwd)
                .with_context(|| format!("listing the models of {}", profile.display()))?;
            let levels: Vec<_> = ThinkingLevel::ALL.iter().map(|l| l.as_str()).collect();
            eprintln!(
                "draftmux: pi's thinking levels, for models that think: {}",
                levels.join(", ")
            );
            models
                .into_iter()
                .map(|model| Row {
                    model: format!("{}/{}", model.provider, model.id),
                    name: None,
                    thinking: Vec::new(),
                })
                .collect()
        }
        BackendArg::Claude => {
            let env = shell_env::ShellEnv::capture();
            let program = env.claude().map_err(|err| anyhow!("{err}"))?;
            let config_dir = var("CLAUDE_CONFIG_DIR").map(PathBuf::from);
            let models = draftmux_claude_rpc::models(
                program,
                env.vars(),
                config_dir.as_deref(),
                &cwd,
                TIMEOUT,
            )
            .map_err(|err| anyhow!(err))?;
            claude_rows(models)
        }
        BackendArg::Opencode => {
            let opencode =
                Opencode::find(&shell_env::ShellEnv::capture()).map_err(|err| anyhow!(err))?;
            let models = draftmux_opencode_rpc::models(&opencode.command(&cwd), TIMEOUT)
                .map_err(|err| anyhow!("listing opencode's models: {err}"))?;
            models
                .into_iter()
                .map(|model| Row {
                    model: format!("{}/{}", model.provider, model.id),
                    name: Some(model.name),
                    thinking: model.variants,
                })
                .collect()
        }
        BackendArg::Agy => {
            let env = shell_env::ShellEnv::capture();
            let program = crate::chat::agy_program(&env).map_err(|err| anyhow!(err))?;
            let options =
                draftmux_acp_rpc::agy::options(program, env.vars().to_vec(), cwd, TIMEOUT)
                    .map_err(|err| anyhow!(err))?;
            agy_rows(&options)?
        }
    };
    let mut out = Vec::new();
    if args.json {
        serde_json::to_writer_pretty(&mut out, &rows)?;
        out.push(b'\n');
    } else {
        out.extend(table(&rows).into_bytes());
    }
    crate::write_output(&mut io::stdout().lock(), &out)
}

/// The agent of the session that runs the command, from the variables its
/// shell sets, as the skill's locator reads them.
pub(crate) fn caller(var: impl Fn(&str) -> Option<std::ffi::OsString>) -> Option<SourceKind> {
    if var("OPENCODE_SESSION_ID").is_some() {
        Some(SourceKind::Opencode)
    } else if var("ANTIGRAVITY_CONVERSATION_ID").is_some() {
        Some(SourceKind::Agy)
    } else if var("PI_SESSION_ID").is_some() {
        Some(SourceKind::Pi)
    } else if var("CLAUDE_CODE_SESSION_ID").is_some() {
        Some(SourceKind::Claude)
    } else if var("CODEX_THREAD_ID").is_some() {
        Some(SourceKind::Codex)
    } else {
        None
    }
}

/// The agent `open` puts a draft from `caller` on without `--backend`;
/// pi when the caller is unknown and the settings follow the source.
fn default_backend(caller: Option<SourceKind>, configured: DraftBackend) -> BackendArg {
    match (caller, configured) {
        (Some(SourceKind::Opencode), _) => BackendArg::Opencode,
        (_, DraftBackend::Codex) => BackendArg::Codex,
        (_, DraftBackend::Pi) => BackendArg::Pi,
        (_, DraftBackend::Agy) => BackendArg::Agy,
        (Some(SourceKind::Claude), DraftBackend::SameAsSource) => BackendArg::Claude,
        (Some(SourceKind::Codex), DraftBackend::SameAsSource) => BackendArg::Codex,
        (Some(SourceKind::Agy), DraftBackend::SameAsSource) => BackendArg::Agy,
        (_, DraftBackend::SameAsSource) => BackendArg::Pi,
    }
}

fn product(backend: BackendArg) -> &'static str {
    match backend {
        BackendArg::Codex => "Codex’s",
        BackendArg::Pi => "pi's",
        BackendArg::Claude => "Claude Code's",
        BackendArg::Agy => "Antigravity's",
        BackendArg::Opencode => "opencode's",
    }
}

/// Claude Code's models, naming the model an alias stands for.
fn claude_rows(models: Vec<draftmux_claude_rpc::ModelInfo>) -> Vec<Row> {
    models
        .into_iter()
        .map(|model| {
            let name = match &model.resolved_model {
                Some(resolved) if *resolved != model.value => {
                    format!("{} ({resolved})", model.display_name)
                }
                _ => model.display_name,
            };
            Row {
                model: model.value,
                name: Some(name),
                thinking: model.effort_levels,
            }
        })
        .collect()
}

/// The values of agy's model option, each with its thought levels.
fn agy_rows(options: &[draftmux_acp_rpc::ConfigOption]) -> Result<Vec<Row>> {
    let flavor = &draftmux_acp_rpc::agy::FLAVOR;
    let find = |id| options.iter().find(|option| option.id == id);
    let models = find(flavor.model_option)
        .ok_or_else(|| anyhow!("Antigravity offers no {} option", flavor.model_option))?;
    let thinking: Vec<String> = find(flavor.thinking_option)
        .map(|option| option.values.iter().map(|(id, _)| id.clone()).collect())
        .unwrap_or_default();
    Ok(models
        .values
        .iter()
        .map(|(id, name)| Row {
            model: id.clone(),
            name: (name != id).then(|| name.clone()),
            thinking: thinking.clone(),
        })
        .collect())
}

/// One model per line, in columns: what `--model` takes, its name and what
/// `--thinking` takes.
fn table(rows: &[Row]) -> String {
    let width = |column: fn(&Row) -> usize| rows.iter().map(column).max().unwrap_or(0);
    let model_width = width(|row| row.model.chars().count());
    let name_width = width(|row| row.name.as_deref().map_or(0, |name| name.chars().count()));
    let mut out = String::new();
    for row in rows {
        let mut line = format!("{:model_width$}", row.model);
        if name_width > 0 {
            line.push_str(&format!(
                "  {:name_width$}",
                row.name.as_deref().unwrap_or("")
            ));
        }
        if !row.thinking.is_empty() {
            line.push_str(&format!("  thinking: {}", row.thinking.join(", ")));
        }
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(model: &str, name: Option<&str>, thinking: &[&str]) -> Row {
        Row {
            model: model.into(),
            name: name.map(str::to_owned),
            thinking: thinking.iter().map(|&level| level.to_owned()).collect(),
        }
    }

    #[test]
    fn default_backend_follows_open() {
        use BackendArg::*;
        use DraftBackend::*;
        let cases = [
            (Some(SourceKind::Opencode), DraftBackend::Pi, Opencode),
            (Some(SourceKind::Codex), SameAsSource, BackendArg::Codex),
            (Some(SourceKind::Claude), SameAsSource, Claude),
            (Some(SourceKind::Claude), DraftBackend::Pi, BackendArg::Pi),
            (Some(SourceKind::Pi), SameAsSource, BackendArg::Pi),
            (Some(SourceKind::Agy), SameAsSource, BackendArg::Agy),
            (Some(SourceKind::Pi), DraftBackend::Agy, BackendArg::Agy),
            (None, SameAsSource, BackendArg::Pi),
        ];
        for (caller, configured, expected) in cases {
            assert_eq!(
                default_backend(caller, configured),
                expected,
                "{caller:?} {configured:?}"
            );
        }
    }

    #[test]
    fn caller_reads_the_locators_variables() {
        let only = |set: &'static str| move |name: &str| (name == set).then(|| "x".into());
        assert_eq!(caller(only("CODEX_THREAD_ID")), Some(SourceKind::Codex));
        assert_eq!(caller(only("PI_SESSION_ID")), Some(SourceKind::Pi));
        assert_eq!(
            caller(only("CLAUDE_CODE_SESSION_ID")),
            Some(SourceKind::Claude)
        );
        assert_eq!(
            caller(only("OPENCODE_SESSION_ID")),
            Some(SourceKind::Opencode)
        );
        assert_eq!(
            caller(only("ANTIGRAVITY_CONVERSATION_ID")),
            Some(SourceKind::Agy)
        );
        assert_eq!(caller(|_| None), None);
    }

    #[test]
    fn claude_rows_name_what_an_alias_stands_for() {
        let info = |value: &str, resolved: Option<&str>| draftmux_claude_rpc::ModelInfo {
            value: value.into(),
            resolved_model: resolved.map(str::to_owned),
            display_name: "Opus 5.5".into(),
            description: String::new(),
            effort_levels: vec!["low".into(), "max".into()],
        };
        let rows = claude_rows(vec![
            info("opus", Some("claude-opus-5-5")),
            info("claude-opus-5-5", Some("claude-opus-5-5")),
        ]);
        assert_eq!(
            rows,
            [
                row("opus", Some("Opus 5.5 (claude-opus-5-5)"), &["low", "max"]),
                row("claude-opus-5-5", Some("Opus 5.5"), &["low", "max"]),
            ]
        );
    }

    #[test]
    fn agy_rows_give_every_model_the_thought_levels() {
        let option = |id: &str, values: &[(&str, &str)]| draftmux_acp_rpc::ConfigOption {
            id: id.into(),
            name: id.into(),
            current: values[0].0.into(),
            values: values
                .iter()
                .map(|&(id, name)| (id.to_owned(), name.to_owned()))
                .collect(),
        };
        let options = [
            option("mode", &[("default", "Default")]),
            option("model", &[("m1", "Model One"), ("m2", "m2")]),
            option("thought_level", &[("low", "Low"), ("high", "High")]),
        ];
        assert_eq!(
            agy_rows(&options).unwrap(),
            [
                row("m1", Some("Model One"), &["low", "high"]),
                row("m2", None, &["low", "high"]),
            ]
        );
        assert!(agy_rows(&options[..1]).is_err());
    }

    #[test]
    fn table_aligns_the_columns() {
        let rows = [
            row("opus", Some("Opus 5.5"), &["low", "high"]),
            row("claude-haiku-4-5", Some("Haiku"), &[]),
        ];
        assert_eq!(
            table(&rows),
            "opus              Opus 5.5  thinking: low, high\n\
             claude-haiku-4-5  Haiku\n"
        );
        assert_eq!(table(&[row("openai/gpt-6", None, &[])]), "openai/gpt-6\n");
    }
}
