//! Serialize chat operations on a worker. Cancellation bypasses the queue.
use super::server::{STARTUP, Server, thread_id};
use draftmux_agent::{
    self as api, Content, Error, Event, History, Message, Model, State, Stop,
    draft::{DraftContext, Ledger, Wording},
};
use draftmux_storage::CodexSession;
use futures::{
    StreamExt,
    channel::{mpsc as stream, oneshot},
    future::BoxFuture,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::process::Command;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};
use uuid::Uuid;

type Job = Box<dyn FnOnce(&mut Worker) + Send>;
type Reply<T> = BoxFuture<'static, Result<T, Error>>;
type Records = stream::UnboundedReceiver<CodexSession>;

struct Agent {
    jobs: mpsc::Sender<Job>,
    cancel: Arc<AtomicBool>,
}

struct Worker {
    command: Command,
    session: CodexSession,
    context: DraftContext,
    cancel: Arc<AtomicBool>,
    events: stream::UnboundedSender<Event>,
    records: stream::UnboundedSender<CodexSession>,
    server: Option<Server>,
    ledger: Ledger,
    models: Option<Vec<super::Model>>,
}

pub fn agent(
    command: Command,
    session: CodexSession,
    context: DraftContext,
) -> Result<(Arc<dyn api::Agent>, api::Events, Records), String> {
    let (jobs, rx) = mpsc::channel::<Job>();
    let (events, out) = stream::unbounded();
    let (records, changes) = stream::unbounded();
    let cancel = Arc::new(AtomicBool::new(false));
    let mut worker = Worker {
        command,
        session,
        context,
        cancel: cancel.clone(),
        events,
        records,
        server: None,
        models: None,
        ledger: Ledger::default(),
    };
    std::thread::Builder::new()
        .name("codex-chat".into())
        .spawn(move || {
            loop {
                match rx.recv_timeout(Duration::from_secs(600)) {
                    Ok(job) => job(&mut worker),
                    Err(mpsc::RecvTimeoutError::Timeout) => worker.server = None,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        })
        .map_err(|e| e.to_string())?;
    Ok((Arc::new(Agent { jobs, cancel }), out.boxed(), changes))
}

fn stopped() -> Error {
    Error {
        kind: api::ErrorKind::Stopped,
        message: "Codex stopped".into(),
    }
}

impl Agent {
    fn request<T: Send + 'static>(
        &self,
        job: impl FnOnce(&mut Worker) -> Result<T, String> + Send + 'static,
    ) -> Reply<T> {
        let (tx, rx) = oneshot::channel();
        let _ = self.jobs.send(Box::new(move |w| {
            let result = job(w);
            if result.is_err() {
                w.server = None;
            }
            let _ = tx.send(result.map_err(|message| Error {
                kind: api::ErrorKind::Other,
                message,
            }));
        }));
        Box::pin(async move { rx.await.map_err(|_| stopped())? })
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl api::Agent for Agent {
    fn capabilities(&self) -> api::Capabilities {
        api::Capabilities {
            model_switching: true,
            default_thinking: true,
        }
    }
    fn focus(&self) -> Result<(), Error> {
        self.jobs
            .send(Box::new(|w| w.emit(Event::Ready(w.state()))))
            .map_err(|_| stopped())
    }
    fn blur(&self) {
        let _ = self.jobs.send(Box::new(|w| w.server = None));
    }
    fn history(&self) -> Reply<History> {
        self.request(|w| {
            let Some(id) = w.session.thread_id else {
                return Ok(History {
                    earlier: 0,
                    messages: vec![],
                    context: None,
                });
            };
            let deadline = Instant::now() + STARTUP;
            let mut server = Server::start(&mut w.command, deadline, &w.cancel)?;
            let result = server.call(
                "thread/read",
                json!({"threadId":id,"includeTurns":true}),
                deadline,
                &w.cancel,
            )?;
            history(&result, w.session.earlier)
        })
    }
    fn prompt(&self, content: Vec<Content>) -> Reply<api::Prompted> {
        let (tx, rx) = oneshot::channel();
        let _ = self.jobs.send(Box::new(move |w| {
            let _ = tx.send(api::Prompted::Running);
            w.emit(Event::RunStarted);
            w.emit(Event::UserMessage(content.clone()));
            w.emit(Event::AssistantStarted);
            let result = w.run(content);
            let aborted = w.cancel.swap(false, Ordering::Relaxed);
            if result.is_err() {
                w.server = None;
            }
            let (text, stop) = match result {
                Ok(message) => (message, Stop::Completed),
                Err(_) if aborted => (String::new(), Stop::Aborted),
                Err(e) => (String::new(), Stop::Error(Some(e))),
            };
            w.emit(Event::AssistantEnded { text, stop });
            w.emit(Event::RunSettled { aborted });
        }));
        Box::pin(async move { rx.await.map_err(|_| stopped()) })
    }
    fn abort(&self) -> Reply<()> {
        self.cancel.store(true, Ordering::Relaxed);
        self.request(|w| {
            w.cancel.store(false, Ordering::Relaxed);
            Ok(())
        })
    }
    fn available_models(&self) -> Reply<Vec<Model>> {
        self.request(|w| {
            Ok(w.models()?
                .iter()
                .map(|m| Model::new("codex", &m.id))
                .collect())
        })
    }
    fn thinking_levels(&self) -> Reply<Vec<String>> {
        self.request(|w| {
            let model = w.session.model.clone();
            Ok(w.models()?
                .iter()
                .find(|m| model.as_ref().map_or(m.is_default, |id| *id == m.id))
                .map(|m| m.levels.clone())
                .unwrap_or_default())
        })
    }
    fn switch_model(&self, model: Model) -> Reply<State> {
        self.request(move |w| {
            w.session.model = Some(model.id);
            w.session.effort = None;
            w.server = None;
            Ok(w.record())
        })
    }
    fn set_thinking(&self, level: Option<String>) -> Reply<State> {
        self.request(move |w| {
            w.session.effort = level;
            w.server = None;
            Ok(w.record())
        })
    }
    fn compact(&self, _instructions: String) -> Reply<()> {
        self.request(|w| {
            if w.session.thread_id.is_none() {
                return Err("No Codex thread to compact".into());
            }
            w.connect()?;
            let deadline = Instant::now() + Duration::from_secs(300);
            let server = w.server.as_mut().unwrap();
            server.call(
                "thread/compact/start",
                json!({"threadId":w.session.thread_id}),
                deadline,
                &w.cancel,
            )?;
            loop {
                let msg = server.next(deadline, &w.cancel)?;
                if msg["method"] == "turn/completed" {
                    if msg["params"]["turn"]["status"] != "completed" {
                        return Err("Codex compaction failed".into());
                    }
                    w.ledger = Ledger::default();
                    w.emit(Event::CompactionEnded {
                        compacted: true,
                        tokens: None,
                        error: None,
                    });
                    return Ok(());
                }
            }
        })
    }
}

#[derive(Deserialize)]
struct Answer {
    message: String,
    draft: Option<String>,
}

const WORDING: Wording = Wording {
    resent: true,
    last_knew: "saw",
    rules: "- Use no tools. The saved text is supplied in <draftmux-draft>. Return a brief chat reply in message. For edits, return the complete new draft including unchanged text in draft. For discussion without edits return null in draft. Draftmux saves the result.",
};

impl Worker {
    fn emit(&self, event: Event) {
        let _ = self.events.unbounded_send(event);
    }
    fn state(&self) -> State {
        State {
            model: self
                .session
                .model
                .as_ref()
                .map(|id| Model::new("codex", id)),
            thinking: self.session.effort.clone(),
            running: None,
        }
    }
    fn record(&self) -> State {
        let _ = self.records.unbounded_send(self.session.clone());
        self.state()
    }
    fn models(&mut self) -> Result<&[super::Model], String> {
        if self.models.is_none() {
            let mut server =
                Server::start(&mut self.command, Instant::now() + STARTUP, &self.cancel)?;
            self.models = Some(super::catalog(&mut server, &self.cancel)?);
        }
        Ok(self.models.as_deref().unwrap())
    }
    fn connect(&mut self) -> Result<(), String> {
        if self.server.is_some() {
            return Ok(());
        }
        let deadline = Instant::now() + STARTUP;
        let mut server = Server::start(&mut self.command, deadline, &self.cancel)?;
        let opened = server.open(&self.session, None, false, deadline, &self.cancel)?;
        self.session.thread_id = Some(thread_id(&opened)?);
        if self.session.model.is_none() {
            self.session.model = opened["model"].as_str().map(str::to_owned);
        }
        self.server = Some(server);
        self.ledger = Ledger::default();
        self.emit(Event::Ready(self.state()));
        Ok(())
    }
    fn run(&mut self, content: Vec<Content>) -> Result<String, String> {
        let fresh = self.session.thread_id.is_none();
        let before =
            std::fs::read_to_string(&self.context.draft_path).map_err(|e| e.to_string())?;
        self.connect()?;
        let mut input: Vec<_> = self
            .ledger
            .blocks_with_text(&self.context, &WORDING, Some(before.clone()), usize::MAX)
            .into_iter()
            .map(|block| {
                let text = block.text;
                json!({"type":"text","text":text})
            })
            .collect();
        input.extend(content.into_iter().map(|part|match part{
            Content::Text(text)=>json!({"type":"text","text":text}),
            Content::Image(image)=>json!({"type":"image","url":format!("data:{};base64,{}",image.media_type,image.data)}),
        }));
        let schema = json!({"type":"object","properties":{"message":{"type":"string"},"draft":{"type":["string","null"]}},"required":["message","draft"],"additionalProperties":false});
        let events = &self.events;
        let result = self.server.as_mut().unwrap().turn(
            &self.session,
            Value::Array(input),
            Some(schema),
            Instant::now() + Duration::from_secs(1800),
            &self.cancel,
            |method, p| {
                if method == "thread/tokenUsage/updated"
                    && let Some(n) = p["tokenUsage"]["last"]["totalTokens"].as_u64()
                {
                    let _ = events.unbounded_send(Event::Context(n));
                }
                Ok(())
            },
        );
        if fresh && result.is_err() {
            // A rejected first turn may have no persisted thread to resume.
            self.session.thread_id = None;
        }
        let result = result?;
        if fresh {
            self.record();
        }
        let answer: Answer =
            serde_json::from_str(&result).map_err(|e| format!("Invalid Codex draft reply: {e}"))?;
        if let Some(text) = answer.draft
            && text != before
        {
            if self.cancel.load(Ordering::Relaxed) {
                return Err("Cancelled".into());
            }
            let path = &self.context.draft_path;
            if std::fs::read_to_string(path).map_err(|e| e.to_string())? != before {
                return Err("The draft changed while Codex was working. Your edits were kept. Ask Codex to retry.".into());
            }
            draftmux_storage::write_atomic(path, text.as_bytes()).map_err(|e| e.to_string())?;
            let id = Uuid::now_v7().to_string();
            self.emit(Event::ToolStarted(api::ToolCall {
                id: id.clone(),
                kind: api::ToolKind::Write {
                    path: path.display().to_string(),
                    content: text.clone(),
                },
            }));
            self.emit(Event::ToolFinished {
                id,
                result: api::ToolResult {
                    output: String::new(),
                    is_error: false,
                    duration: None,
                    patch: None,
                },
                draft_write: true,
            });
            self.ledger.seen = Some(text);
        }
        Ok(answer.message)
    }
}

fn history(reply: &Value, earlier: usize) -> Result<History, String> {
    let turns = reply["thread"]["turns"]
        .as_array()
        .ok_or("Missing Codex history")?;
    let mut messages = Vec::new();
    for turn in turns.iter().skip(earlier) {
        for item in turn["items"].as_array().into_iter().flatten() {
            match item["type"].as_str() {
                Some("userMessage") => {
                    let parts = item["content"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|v| {
                            if let Some(text) = v["text"].as_str() {
                                return (!api::draft::is_context_block(text))
                                    .then(|| Content::Text(text.into()));
                            }
                            let (media, data) = v["url"]
                                .as_str()?
                                .strip_prefix("data:")?
                                .split_once(";base64,")?;
                            Some(Content::Image(api::Image {
                                media_type: media.into(),
                                data: data.into(),
                            }))
                        })
                        .collect::<Vec<_>>();
                    if !parts.is_empty() {
                        messages.push(Message::User(parts));
                    }
                }
                Some("agentMessage") => {
                    if let Some(text) = item["text"].as_str() {
                        let text = serde_json::from_str::<Answer>(text)
                            .map_or_else(|_| text.into(), |a| a.message);
                        messages.push(Message::Assistant {
                            text,
                            tool_calls: vec![],
                            stop: Stop::Completed,
                        });
                    }
                }
                Some("contextCompaction") => messages.push(Message::Compacted),
                _ => {}
            }
        }
    }
    Ok(History {
        earlier,
        messages,
        context: None,
    })
}
#[test]
fn history_omits_inherited_turns_and_decodes_structured_edits() {
    let result = json!({"thread":{"turns":[
        {"items":[{"type":"agentMessage","text":"original"}]},
        {"items":[
            {"type":"userMessage","content":[
                {"type":"text","text":"<draftmux-draft>hidden</draftmux-draft>"},
                {"type":"text","text":"shorten"},
                {"type":"image","url":"data:image/png;base64,abc"}
            ]},
            {"type":"agentMessage","text":r#"{"message":"Done","draft":"new text"}"#}
        ]}
    ]}});
    let history = history(&result, 1).unwrap();
    assert_eq!(
        history.messages,
        vec![
            Message::User(vec![
                Content::Text("shorten".into()),
                Content::Image(api::Image {
                    media_type: "image/png".into(),
                    data: "abc".into()
                })
            ]),
            Message::Assistant {
                text: "Done".into(),
                tool_calls: vec![],
                stop: Stop::Completed
            }
        ]
    );
}
