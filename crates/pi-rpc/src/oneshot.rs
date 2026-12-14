//! One-off pi requests about a draft, such as selection actions, through
//! the [`draftmux_agent::generation`] contract.
//!
//! In full mode a request continues a copy of the draft's session in a temporary
//! directory: `pi --mode json -p --session <temp>/<copy> -e <ext>`. The copy
//! keeps the session ID, which OpenAI providers key their prompt cache on.
//! It runs with the draft's profile and cwd, the prompt on stdin and
//! `DRAFTMUX_MODE=selection`, so the extension blocks every tool call, and
//! with the chat's cache retention ([`long_cache_retention`]), so each reads
//! what the other cached. pi loads the session before it reads the prompt,
//! so the request can start ahead of it.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use draftmux_agent::generation::{self, Cancelled, Event, Failure, Stop, Usage};
use draftmux_process::{Lines, Spawned};
use serde_json::Value;

use crate::{ThinkingLevel, long_cache_retention};

/// The most a line of pi's output may hold.
const MAX_BYTES: usize = 1024 * 1024;

/// A request on a draft's pi session.
pub struct Oneshot {
    /// A command for the pi executable.
    pub pi: Command,
    pub cwd: PathBuf,
    /// The draft's session file, which the request continues a copy of.
    pub session_file: PathBuf,
    /// Start without history, inheriting only model and thinking settings.
    pub fresh: bool,
    /// The draft's profile, `PI_CODING_AGENT_DIR`.
    pub agent_dir: PathBuf,
    /// The bundled extension.
    pub extension: PathBuf,
    /// `provider/model`; none keeps the model pi restores from the session,
    /// which reuses the session's prompt cache.
    pub model: Option<String>,
    /// Sent with `model` only; pi restores the session's otherwise.
    pub thinking: Option<ThinkingLevel>,
    /// Off runs pi with `--no-context-files`, as the draft's own pi.
    pub context_files: bool,
}

impl generation::Oneshot for Oneshot {
    fn conversation(&self) -> Result<Option<PathBuf>, String> {
        Ok(Some(self.session_file.clone()))
    }

    fn start(self: Box<Self>, temp_parent: &Path) -> Result<Box<dyn generation::Started>, String> {
        let temp = temp_dir(temp_parent)?;
        let mut request = *self;
        let command = if request.fresh {
            if request.model.is_none() {
                (request.model, request.thinking) = session_settings(&request.session_file)?;
            }
            request.command(None)
        } else {
            let copy = temp.path().join(
                request
                    .session_file
                    .file_name()
                    .ok_or("The draft's session has no file name")?,
            );
            std::fs::copy(&request.session_file, &copy).map_err(|err| {
                format!(
                    "Couldn't copy the draft's session {}: {err}",
                    request.session_file.display()
                )
            })?;
            request.command(Some(&copy))
        };
        Ok(Box::new(Started {
            process: Spawned::spawn("pi", command, true)?,
            _temp: temp,
        }))
    }
}

/// Follow the active branch back from the leaf. An assistant message also
/// records the model, including in sessions without a model change entry.
fn session_settings(path: &Path) -> Result<(Option<String>, Option<ThinkingLevel>), String> {
    let data = std::fs::read_to_string(path)
        .map_err(|err| format!("Couldn't read pi model settings: {err}"))?;
    let mut parent = None;
    let mut model = None;
    let mut thinking = None;
    for line in data.lines().rev().filter(|line| !line.trim().is_empty()) {
        let entry: Value = serde_json::from_str(line)
            .map_err(|err| format!("Couldn't read pi model settings: {err}"))?;
        if parent.as_deref().is_some_and(|id| entry["id"] != id) {
            continue;
        }
        let message = &entry["message"];
        if model.is_none() {
            let pair = match entry["type"].as_str() {
                Some("model_change") => Some((&entry["provider"], &entry["modelId"])),
                Some("message") if message["role"] == "assistant" => {
                    Some((&message["provider"], &message["model"]))
                }
                _ => None,
            };
            if let Some((provider, id)) = pair {
                model = provider
                    .as_str()
                    .zip(id.as_str())
                    .map(|(p, m)| format!("{p}/{m}"));
            }
        }
        if thinking.is_none() && entry["type"] == "thinking_level_change" {
            thinking = entry["thinkingLevel"]
                .as_str()
                .and_then(ThinkingLevel::parse);
        }
        parent = entry["parentId"].as_str().map(str::to_owned);
        if parent.is_none() || (model.is_some() && thinking.is_some()) {
            break;
        }
    }
    Ok((model, thinking))
}

/// A directory of its own in `parent` for a request's files.
pub(crate) fn temp_dir(parent: &Path) -> Result<tempfile::TempDir, String> {
    tempfile::Builder::new()
        .prefix("draftmux-selection-")
        .tempdir_in(parent)
        .map_err(|err| format!("Couldn't create a temporary session directory: {err}"))
}

impl Oneshot {
    /// Without a copy pi starts without persistence. Full mode continues
    /// `session_copy`, a copy of the draft's session that
    /// keeps its session ID: OpenAI providers key their prompt cache on it,
    /// so the request reads the cache the draft's chat and earlier requests
    /// wrote, where a fork's new ID would miss it every time.
    fn command(mut self, session_copy: Option<&Path>) -> Command {
        let pi = &mut self.pi;
        // The prompt goes to stdin, which pi reads as the prompt: Windows
        // limits a command line to 32K characters, and a `.cmd` shim's
        // arguments can't span lines.
        pi.args(["--mode", "json"]).arg("-p");
        if let Some(copy) = session_copy {
            pi.arg("--session").arg(copy);
            if self.model.is_none() {
                crate::agent::apply_empty_session_model(pi, copy);
            }
        } else {
            pi.arg("--no-session");
        }
        pi.arg("-e").arg(&self.extension);
        if !self.context_files {
            pi.arg("--no-context-files");
        }
        if let Some(model) = &self.model {
            pi.arg("--model").arg(model);
        }
        if (self.model.is_some() || self.fresh)
            && let Some(thinking) = self.thinking
        {
            pi.arg("--thinking").arg(thinking.as_str());
        }
        pi.current_dir(&self.cwd)
            .env("PI_CODING_AGENT_DIR", &self.agent_dir)
            .env("DRAFTMUX_MODE", "selection")
            // The captured environment can carry values from a pi session
            // the app was launched from; selection mode reads none of them.
            .env_remove("DRAFTMUX_DRAFT_PATH")
            .env_remove("DRAFTMUX_INSTRUCTIONS")
            .env_remove("DRAFTMUX_SUMMARY");
        // The same retention as the draft's chat, so each reads what the
        // other cached.
        long_cache_retention(pi);
        self.pi
    }
}

/// pi started on its session copy, waiting for the prompt on stdin.
struct Started {
    // Dropped before the directory, so pi has exited when it goes.
    process: Spawned,
    _temp: tempfile::TempDir,
}

impl generation::Started for Started {
    fn exited(&mut self) -> bool {
        self.process.exited()
    }

    fn run(
        self: Box<Self>,
        prompt: &str,
        timeout: Duration,
        cancel: &AtomicBool,
        on_event: &mut dyn FnMut(Event) -> Result<(), String>,
    ) -> Result<(), Failure> {
        let Started { process, _temp } = *self;
        let mut lines = Lines::new(MAX_BYTES);
        let mut decoder = Decoder::default();
        let finished = process.finish(Some(prompt), timeout, Some(cancel), |chunk| {
            lines.feed(
                chunk,
                || "pi's selection event was too large".to_owned(),
                |line| decoder.line(line, on_event),
            )
        });
        finished.map_err(|err| Failure::of(err, cancel, Cancelled::Terminated))?;
        if lines.incomplete() {
            return Err(Failure::Failed(
                "pi's selection event was incomplete".into(),
            ));
        }
        Ok(())
    }
}

/// pi's `--mode json` events as [`Event`]s.
#[derive(Default)]
struct Decoder {
    /// The current reply has text.
    wrote: bool,
}

impl Decoder {
    fn line(
        &mut self,
        line: &[u8],
        emit: &mut dyn FnMut(Event) -> Result<(), String>,
    ) -> Result<(), String> {
        let event: Value = serde_json::from_slice(line)
            .map_err(|_| "pi printed an invalid selection event".to_owned())?;
        self.event(&event, emit)
    }

    fn event(
        &mut self,
        event: &Value,
        emit: &mut dyn FnMut(Event) -> Result<(), String>,
    ) -> Result<(), String> {
        match event["type"].as_str() {
            Some("message_start") if event["message"]["role"] == "assistant" => self.reset(emit),
            Some("auto_retry_start") => self.reset(emit),
            Some("message_update") => {
                let delta = &event["assistantMessageEvent"];
                match delta["type"].as_str() {
                    Some("text_start") if self.wrote => emit(Event::Text("\n\n".into())),
                    Some("thinking_start") => emit(Event::Thinking),
                    Some("text_delta") => {
                        let text = delta["delta"]
                            .as_str()
                            .ok_or("pi sent an invalid text delta")?;
                        self.wrote |= !text.is_empty();
                        emit(Event::Text(text.to_owned()))
                    }
                    _ => Ok(()),
                }
            }
            Some("message_end") if event["message"]["role"] == "assistant" => {
                let message = &event["message"];
                let usage = &message["usage"];
                emit(Event::Usage(usage["input"].is_u64().then(|| {
                    let count = |key: &str| usage[key].as_u64().unwrap_or(0);
                    Usage {
                        input: count("input"),
                        cache_read: count("cacheRead"),
                        cache_write: count("cacheWrite"),
                        output: count("output"),
                    }
                })))?;
                let reply = if message["stopReason"] == "stop" {
                    Ok(message["content"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|part| part["type"] == "text")
                        .filter_map(|part| part["text"].as_str())
                        .collect::<Vec<_>>()
                        .join("\n\n"))
                } else {
                    Err(match message["stopReason"].as_str() {
                        Some("length") => Stop::Truncated,
                        Some("aborted") => Stop::Cancelled,
                        _ => Stop::Unfinished,
                    })
                };
                emit(Event::Reply(reply))
            }
            Some("agent_settled") if event["aborted"] == false => emit(Event::Settled),
            Some("agent_settled") => emit(Event::Reply(Err(Stop::Cancelled))),
            _ => Ok(()),
        }
    }

    fn reset(&mut self, emit: &mut dyn FnMut(Event) -> Result<(), String>) -> Result<(), String> {
        self.wrote = false;
        emit(Event::Reset)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// The events `lines` decode to, fed a byte at a time to split inside
    /// Unicode, JSON strings and line framing.
    fn decode(lines: &[Value]) -> Result<Vec<Event>, String> {
        let mut framing = Lines::new(MAX_BYTES);
        let mut decoder = Decoder::default();
        let mut events = Vec::new();
        for line in lines {
            let mut bytes = serde_json::to_vec(line).unwrap();
            bytes.push(b'\n');
            for byte in bytes {
                framing.feed(
                    &[byte],
                    || "too large".to_owned(),
                    |line| {
                        decoder.line(line, &mut |event| {
                            events.push(event);
                            Ok(())
                        })
                    },
                )?;
            }
        }
        Ok(events)
    }

    fn delta(text: &str) -> Value {
        json!({"type":"message_update", "assistantMessageEvent":{"type":"text_delta","delta":text}})
    }

    fn end(text: &str, reason: &str) -> Value {
        json!({"type":"message_end","message":{"role":"assistant","stopReason":reason,"content":[{"type":"text","text":text}]}})
    }

    fn text(text: &str) -> Event {
        Event::Text(text.into())
    }

    #[test]
    fn replies_retries_and_settlement() {
        let events = decode(&[
            json!({"type":"message_start","message":{"role":"user"}}),
            json!({"type":"message_start","message":{"role":"assistant"}}),
            json!({"type":"message_update","assistantMessageEvent":{"type":"text_start"}}),
            delta("café 🙂"),
            json!({"type":"message_update","assistantMessageEvent":{"type":"text_start"}}),
            json!({"type":"auto_retry_start"}),
            json!({"type":"message_update","assistantMessageEvent":{"type":"text_start"}}),
            delta("new"),
            end("new", "stop"),
            json!({"type":"agent_settled","aborted":false}),
        ])
        .unwrap();
        assert_eq!(
            events,
            [
                Event::Reset,
                text("café 🙂"),
                text("\n\n"),
                Event::Reset,
                text("new"),
                Event::Usage(None),
                Event::Reply(Ok("new".into())),
                Event::Settled,
            ]
        );
    }

    #[test]
    fn stop_reasons_and_an_aborted_settlement_end_without_text() {
        for (reason, stop) in [
            ("length", Stop::Truncated),
            ("aborted", Stop::Cancelled),
            ("error", Stop::Unfinished),
        ] {
            assert_eq!(
                decode(&[end("x", reason)]).unwrap()[1],
                Event::Reply(Err(stop))
            );
        }
        assert_eq!(
            decode(&[json!({"type":"agent_settled","aborted":true})]).unwrap(),
            [Event::Reply(Err(Stop::Cancelled))]
        );
    }

    #[test]
    fn the_reply_s_text_blocks_join_with_a_blank_line() {
        let end = json!({"type":"message_end","message":{"role":"assistant","stopReason":"stop",
            "content":[{"type":"thinking","thinking":"hmm"},{"type":"text","text":"a"},{"type":"text","text":"b"}]}});
        assert_eq!(
            decode(&[end]).unwrap()[1],
            Event::Reply(Ok("a\n\nb".into()))
        );
    }

    #[test]
    fn usage_comes_from_the_reply_s_end() {
        let mut end = end(r#"{"alternatives":["a"]}"#, "stop");
        end["message"]["usage"] =
            json!({"input": 4, "output": 96, "cacheRead": 193973, "cacheWrite": 391});
        assert_eq!(
            decode(&[end]).unwrap()[0],
            Event::Usage(Some(Usage {
                input: 4,
                cache_read: 193973,
                cache_write: 391,
                output: 96,
            }))
        );
    }

    #[test]
    fn thinking_starts_are_reported() {
        let thinking = json!({"type": "message_update",
            "assistantMessageEvent": {"type": "thinking_start", "contentIndex": 0}});
        let delta = json!({"type": "message_update",
            "assistantMessageEvent": {"type": "thinking_delta", "delta": "hmm"}});
        assert_eq!(
            decode(&[thinking.clone(), delta, thinking]).unwrap(),
            [Event::Thinking, Event::Thinking]
        );
    }

    #[test]
    fn invalid_or_oversized_events_fail() {
        let mut decoder = Decoder::default();
        assert_eq!(
            decoder.line(b"not json\n", &mut |_| Ok(())).unwrap_err(),
            "pi printed an invalid selection event"
        );
        let bad = json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta"}});
        assert_eq!(
            decoder.event(&bad, &mut |_| Ok(())).unwrap_err(),
            "pi sent an invalid text delta"
        );
        let mut lines = Lines::new(MAX_BYTES);
        assert!(
            lines
                .feed(&vec![b'x'; MAX_BYTES + 1], || (), |_| Ok(()))
                .is_err()
        );
    }

    #[test]
    fn fresh_settings_follow_the_active_branch() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("draft.jsonl");
        std::fs::write(
            &file,
            r#"{"type":"model_change","id":"a","provider":"p","modelId":"m"}
{"type":"model_change","id":"b","parentId":"a","provider":"other","modelId":"other"}
{"type":"thinking_level_change","id":"c","parentId":"a","thinkingLevel":"high"}
{"type":"message","id":"d","parentId":"c","message":{"role":"user","content":"private"}}"#,
        )
        .unwrap();
        assert_eq!(
            session_settings(&file).unwrap(),
            (Some("p/m".into()), Some(ThinkingLevel::High))
        );
    }

    #[test]
    fn command_continues_the_session_copy_with_selection_mode() {
        let oneshot = |pi: Command| Oneshot {
            pi,
            cwd: "/repo".into(),
            fresh: false,
            session_file: "/drafts/s.jsonl".into(),
            agent_dir: "/profile".into(),
            extension: "/ext/draftmux.ts".into(),
            model: None,
            thinking: None,
            context_files: true,
        };
        let mut fresh = oneshot(Command::new("pi"));
        fresh.fresh = true;
        let cmd = fresh.command(None);
        assert!(cmd.get_args().any(|arg| arg == "--no-session"));
        assert!(!cmd.get_args().any(|arg| arg == "--session"));
        let empty = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(
            empty.path(),
            r#"{"type":"model_change","provider":"p","modelId":"draft"}"#,
        )
        .unwrap();
        let mut selection = oneshot(Command::new("pi"));
        let inherited = oneshot(Command::new("pi")).command(Some(empty.path()));
        assert!(inherited.get_args().any(|arg| arg == "p/draft"));
        selection.model = Some("p/selection".into());
        let overridden = selection.command(Some(empty.path()));
        assert!(!overridden.get_args().any(|arg| arg == "p/draft"));
        assert!(overridden.get_args().any(|arg| arg == "p/selection"));

        let args = |oneshot: Oneshot| -> Vec<String> {
            oneshot
                .command(Some(Path::new("/tmp/s/s.jsonl")))
                .get_args()
                .map(|a| a.to_string_lossy().into_owned())
                .collect()
        };

        assert_eq!(
            args(oneshot(Command::new("pi"))),
            [
                "--mode",
                "json",
                "-p",
                "--session",
                "/tmp/s/s.jsonl",
                "-e",
                "/ext/draftmux.ts"
            ]
        );
        let command = oneshot(Command::new("pi")).command(Some(Path::new("/tmp/s/s.jsonl")));
        assert_eq!(command.get_current_dir(), Some(Path::new("/repo")));
        let envs: Vec<_> = command.get_envs().collect();
        assert!(envs.contains(&("PI_CODING_AGENT_DIR".as_ref(), Some("/profile".as_ref()))));
        assert!(envs.contains(&("DRAFTMUX_MODE".as_ref(), Some("selection".as_ref()))));
        assert!(envs.contains(&("DRAFTMUX_INSTRUCTIONS".as_ref(), None)));
        assert!(envs.contains(&("DRAFTMUX_SUMMARY".as_ref(), None)));
        assert!(envs.contains(&("PI_CACHE_RETENTION".as_ref(), Some("long".as_ref()))));
        let mut chosen = Command::new("pi");
        chosen.env("PI_CACHE_RETENTION", "none");
        assert!(
            oneshot(chosen)
                .command(Some(Path::new("/s.jsonl")))
                .get_envs()
                .any(|env| env == ("PI_CACHE_RETENTION".as_ref(), Some("none".as_ref()))),
            "the user's retention is kept"
        );

        let mut thinking = oneshot(Command::new("pi"));
        thinking.thinking = Some(ThinkingLevel::High);
        assert_eq!(args(thinking).len(), 7, "thinking only with a model");
        let mut model = oneshot(Command::new("pi"));
        model.thinking = Some(ThinkingLevel::High);
        model.model = Some("anthropic/claude-haiku-5-5".into());
        assert_eq!(
            args(model)[7..],
            [
                "--model",
                "anthropic/claude-haiku-5-5",
                "--thinking",
                "high"
            ]
        );
        let mut no_context = oneshot(Command::new("pi"));
        no_context.context_files = false;
        assert_eq!(args(no_context)[7], "--no-context-files");
    }

    #[cfg(unix)]
    #[test]
    fn a_request_runs_on_a_copy_that_is_gone_afterwards() {
        use draftmux_agent::generation::Oneshot as _;

        let drafts = tempfile::tempdir().unwrap();
        let parent = tempfile::tempdir().unwrap();
        let session_file = drafts.path().join("s.jsonl");
        std::fs::write(&session_file, "{}\n").unwrap();
        let mut pi = Command::new("/bin/sh");
        pi.args([
            "-c",
            r#"cat >/dev/null; echo '{"type":"auto_retry_start"}'; echo 'No API key' >&2; exit 1"#,
        ]);
        let oneshot = Box::new(Oneshot {
            pi,
            cwd: parent.path().into(),
            fresh: false,
            session_file: session_file.clone(),
            agent_dir: "/profile".into(),
            extension: "/ext".into(),
            model: None,
            thinking: None,
            context_files: true,
        });
        assert_eq!(oneshot.conversation().unwrap(), Some(session_file));
        let started = oneshot.start(parent.path()).unwrap();
        let mut events = Vec::new();
        let result = started.run(
            "prompt",
            Duration::from_secs(10),
            &AtomicBool::new(false),
            &mut |event| {
                events.push(event);
                Ok(())
            },
        );
        assert_eq!(result, Err(Failure::Failed("No API key".into())));
        assert_eq!(events, [Event::Reset]);
        assert_eq!(std::fs::read_dir(parent.path()).unwrap().count(), 0);
    }
}
