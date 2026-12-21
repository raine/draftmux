//! One stdio app-server, with one outstanding request at a time.
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};

use draftmux_storage::CodexSession;
use serde_json::{Value, json};
use uuid::Uuid;

pub struct Server {
    child: Child,
    group: draftmux_process::Group,
    input: ChildStdin,
    output: mpsc::Receiver<Value>,
    serial: u64,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.group.kill();
        let _ = self.child.wait();
    }
}

pub const STARTUP: Duration = Duration::from_secs(60);

impl Server {
    pub fn start(
        command: &mut Command,
        deadline: Instant,
        cancel: &AtomicBool,
    ) -> Result<Self, String> {
        let mut server = Self::spawn(command)?;
        server.initialize(deadline, cancel)?;
        Ok(server)
    }

    pub fn spawn(command: &mut Command) -> Result<Self, String> {
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let (mut child, group) =
            draftmux_process::spawn(command).map_err(|e| format!("Starting Codex: {e}"))?;
        let input = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, output) = mpsc::channel();
        let server = Self {
            child,
            group,
            input,
            output,
            serial: 0,
        };
        std::thread::Builder::new()
            .name("codex-output".into())
            .spawn(move || {
                for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                    if let Ok(value) = serde_json::from_str(&line)
                        && tx.send(value).is_err()
                    {
                        break;
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(server)
    }

    pub fn exited(&mut self) -> bool {
        !matches!(self.child.try_wait(), Ok(None))
    }

    pub fn initialize(&mut self, deadline: Instant, cancel: &AtomicBool) -> Result<(), String> {
        self.call("initialize",json!({
            "clientInfo":{"name":"draftmux","title":"Draftmux","version":env!("CARGO_PKG_VERSION")},
            "capabilities":{"experimentalApi":true}
        }),deadline,cancel)?;
        self.send(json!({"method":"initialized"}))
    }

    fn send(&mut self, value: Value) -> Result<(), String> {
        writeln!(self.input, "{value}").map_err(|e| format!("Sending to Codex: {e}"))
    }

    pub fn next(&mut self, deadline: Instant, cancel: &AtomicBool) -> Result<Value, String> {
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err("Codex cancelled".into());
            }
            if Instant::now() >= deadline {
                return Err("Codex timed out".into());
            }
            let msg = match self.output.recv_timeout(Duration::from_millis(50)) {
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(_) => return Err("Codex app-server exited before replying. Check your Codex installation and login.".into()),
                Ok(msg) => msg,
            };
            if msg.get("method").is_some() && msg.get("id").is_some() {
                self.send(json!({"id":msg["id"],"error":{"code":-32601,"message":"Draftmux does not approve tool requests"}}))?;
                continue;
            }
            return Ok(msg);
        }
    }

    pub fn call(
        &mut self,
        method: &str,
        params: Value,
        deadline: Instant,
        cancel: &AtomicBool,
    ) -> Result<Value, String> {
        self.serial += 1;
        self.send(json!({"method":method,"params":params,"id":self.serial}))?;
        loop {
            let msg = self.next(deadline, cancel)?;
            if msg["id"] != self.serial {
                continue;
            }
            if let Some(err) = msg["error"]["message"].as_str() {
                return Err(format!("Codex {method}: {err}"));
            }
            return msg
                .get("result")
                .cloned()
                .ok_or_else(|| format!("Missing Codex {method} result"));
        }
    }

    pub fn open(
        &mut self,
        session: &CodexSession,
        fork: Option<Uuid>,
        ephemeral: bool,
        deadline: Instant,
        cancel: &AtomicBool,
    ) -> Result<Value, String> {
        let mut params = json!({
            "sandbox":"read-only","approvalPolicy":"never","environments":[],
            "model":session.model,"developerInstructions": if ephemeral {
                "Answer the selection request directly. Use no tools and do not edit files."
            } else {
                "You are in Draftmux. Follow the draftmux instructions in the prompt. Never use tools or change files. Draftmux applies your structured reply."
            }
        });
        let method = if let Some(id) = fork {
            params["threadId"] = json!(id);
            params["excludeTurns"] = json!(ephemeral);
            params["ephemeral"] = json!(ephemeral);
            "thread/fork"
        } else if let Some(id) = session.thread_id {
            params["threadId"] = json!(id);
            params["excludeTurns"] = json!(true);
            "thread/resume"
        } else {
            params["ephemeral"] = json!(ephemeral);
            "thread/start"
        };
        let response = self.call(method, params, deadline, cancel)?;
        if response["sandbox"]["type"] != "readOnly" {
            return Err("Codex did not accept the read-only sandbox".into());
        }
        let id = thread_id(&response)?;
        if fork == Some(id)
            || (fork.is_none() && session.thread_id.is_some_and(|expected| expected != id))
        {
            return Err("Codex returned an unexpected thread".into());
        }
        Ok(response)
    }

    pub fn turn(
        &mut self,
        session: &CodexSession,
        input: Value,
        schema: Option<Value>,
        deadline: Instant,
        cancel: &AtomicBool,
        mut event: impl FnMut(&str, &Value) -> Result<(), String>,
    ) -> Result<String, String> {
        let params = json!({"threadId":session.thread_id,"input":input,"model":session.model,
            "effort":session.effort,"outputSchema":schema,"approvalPolicy":"never",
            "sandboxPolicy":{"type":"readOnly","networkAccess":false},"environments":[]});
        let started = self.call("turn/start", params, deadline, cancel)?;
        let turn = started["turn"]["id"]
            .as_str()
            .ok_or("Missing Codex turn ID")?;
        let mut answer = None;
        loop {
            let msg = self.next(deadline, cancel)?;
            let p = &msg["params"];
            let method = msg["method"].as_str().unwrap_or_default();
            if method == "turn/completed" && p["turn"]["id"] == turn {
                if p["turn"]["status"] != "completed" {
                    return Err(p["turn"]["error"]["message"]
                        .as_str()
                        .unwrap_or("Codex turn did not complete")
                        .to_owned());
                }
                return answer.ok_or_else(|| "Codex returned no answer".into());
            }
            if p["turnId"] != turn {
                continue;
            }
            if method == "item/completed"
                && p["item"]["type"] == "agentMessage"
                && p["item"]["phase"] != "commentary"
            {
                answer = p["item"]["text"].as_str().map(str::to_owned);
            }
            event(method, p)?;
        }
    }
}

pub fn thread_id(response: &Value) -> Result<Uuid, String> {
    serde_json::from_value(response["thread"]["id"].clone())
        .map_err(|_| "Missing Codex thread ID".into())
}
