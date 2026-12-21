//! Native Codex threads over the local app-server stdio protocol.
mod chat;
mod server;
pub use chat::agent;

use draftmux_agent::generation::{self, Cancelled, Event, Failure};
use draftmux_storage::CodexSession;
use serde_json::{Value, json};
use server::{STARTUP, Server, thread_id};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};
use uuid::Uuid;

pub fn configure(mut command: Command, cwd: &Path, session: &CodexSession) -> Command {
    if let Some(home) = &session.home {
        command.env("CODEX_HOME", home);
    }
    command
        .current_dir(cwd)
        .env_remove("CODEX_THREAD_ID")
        .args([
            "app-server",
            "-c",
            "features.hooks=false",
            "-c",
            "features.apps=false",
            "-c",
            "mcp_servers={}",
        ]);
    command
}

/// Snapshot the source before the caller can continue its conversation.
pub fn fork(mut command: Command, id: Uuid, session: &mut CodexSession) -> Result<(), String> {
    let deadline = Instant::now() + STARTUP;
    let cancel = AtomicBool::new(false);
    let mut server = Server::start(&mut command, deadline, &cancel)?;
    // A fork otherwise picks the server's default, even when the source
    // selected a different model during the conversation.
    if session.model.is_none() {
        let source = server.call(
            "thread/read",
            json!({"threadId":id,"includeTurns":false}),
            deadline,
            &cancel,
        )?;
        session.model = source["thread"]["model"].as_str().map(str::to_owned);
        if session.effort.is_none() {
            session.effort = source["thread"]["reasoningEffort"]
                .as_str()
                .map(str::to_owned);
        }
    }
    let result = server.open(session, Some(id), false, deadline, &cancel)?;
    session.thread_id = Some(thread_id(&result)?);
    session.earlier = result["thread"]["turns"]
        .as_array()
        .ok_or("Missing Codex thread history")?
        .len();
    if session.model.is_none() {
        session.model = result["model"].as_str().map(str::to_owned);
    }
    Ok(())
}

pub struct Model {
    pub id: String,
    pub name: Option<String>,
    pub levels: Vec<String>,
    pub is_default: bool,
}

fn catalog(server: &mut Server, cancel: &AtomicBool) -> Result<Vec<Model>, String> {
    let deadline = Instant::now() + STARTUP;
    let mut models = Vec::new();
    let mut cursor = Value::Null;
    loop {
        let reply = server.call("model/list", json!({"cursor":cursor}), deadline, cancel)?;
        for entry in reply["data"].as_array().ok_or("Missing Codex model list")? {
            let Some(id) = entry["model"].as_str() else {
                continue;
            };
            let levels = entry["supportedReasoningEfforts"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v["reasoningEffort"].as_str().map(str::to_owned))
                .collect();
            models.push(Model {
                is_default: entry["isDefault"] == true,
                id: id.into(),
                name: entry["displayName"].as_str().map(str::to_owned),
                levels,
            });
        }
        cursor = reply["nextCursor"].clone();
        if cursor.is_null() {
            return Ok(models);
        }
    }
}

pub fn models(mut command: Command) -> Result<Vec<Model>, String> {
    let cancel = AtomicBool::new(false);
    catalog(
        &mut Server::start(&mut command, Instant::now() + STARTUP, &cancel)?,
        &cancel,
    )
}

pub struct Selection {
    pub command: Command,
    pub session: CodexSession,
    pub fresh: bool,
    pub descriptor: PathBuf,
}

impl generation::Oneshot for Selection {
    fn conversation(&self) -> Result<Option<PathBuf>, String> {
        Ok(Some(self.descriptor.clone()))
    }
    fn start(mut self: Box<Self>, _: &Path) -> Result<Box<dyn generation::Started>, String> {
        let server = Server::spawn(&mut self.command)?;
        Ok(Box::new(Started {
            server,
            session: self.session,
            fresh: self.fresh,
        }))
    }
}

struct Started {
    server: Server,
    session: CodexSession,
    fresh: bool,
}

impl generation::Started for Started {
    fn exited(&mut self) -> bool {
        self.server.exited()
    }
    fn run(
        mut self: Box<Self>,
        prompt: &str,
        timeout: Duration,
        cancel: &AtomicBool,
        on_event: &mut dyn FnMut(Event) -> Result<(), String>,
    ) -> Result<(), Failure> {
        let deadline = Instant::now() + timeout;
        let mut run =
            || -> Result<(), String> {
                let server = &mut self.server;
                server.initialize(deadline, cancel)?;
                let source = self.session.thread_id.take().filter(|_| !self.fresh);
                let opened = server.open(&self.session, source, true, deadline, cancel)?;
                self.session.thread_id = Some(thread_id(&opened)?);
                let input = json!([{"type":"text","text":prompt}]);
                let text =
                    server.turn(&self.session, input, None, deadline, cancel, |method, p| {
                        match method {
                            "thread/tokenUsage/updated" => {
                                let usage = &p["tokenUsage"]["last"];
                                let cache_read =
                                    usage["cachedInputTokens"].as_u64().unwrap_or_default();
                                on_event(Event::Usage(Some(generation::Usage {
                                    input: usage["inputTokens"]
                                        .as_u64()
                                        .unwrap_or_default()
                                        .saturating_sub(cache_read),
                                    cache_read,
                                    cache_write: 0,
                                    output: usage["outputTokens"].as_u64().unwrap_or_default(),
                                })))
                            }
                            "item/started" if p["item"]["type"] == "agentMessage" => {
                                on_event(Event::Reset)
                            }
                            "item/started" if p["item"]["type"] == "reasoning" => {
                                on_event(Event::Thinking)
                            }
                            "item/agentMessage/delta" => on_event(Event::Text(
                                p["delta"].as_str().unwrap_or_default().into(),
                            )),
                            _ => Ok(()),
                        }
                    })?;
                on_event(Event::Done(Ok(Some(text))))
            };
        run().map_err(|e| Failure::of(e, cancel, Cancelled::Terminated))
    }
}
#[cfg(test)]
mod tests;
