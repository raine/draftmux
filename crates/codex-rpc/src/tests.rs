use super::*;
use draftmux_agent::{Content, Event as ChatEvent, draft::DraftContext, generation::Oneshot};
use futures::{StreamExt, executor::block_on};

#[test]
#[ignore = "calls the signed-in Codex model"]
fn codex_fork_edit_resume_and_select() {
    let dir = tempfile::tempdir().unwrap();
    let draft = dir.path().join("draft.md");
    std::fs::write(&draft, "before").unwrap();
    let command = || configure(Command::new("codex"), dir.path(), &Default::default());
    let cancel = AtomicBool::new(false);
    let deadline = Instant::now() + Duration::from_secs(150);
    let mut source = Server::start(&mut command(), deadline, &cancel).unwrap();
    let opened = source
        .open(&Default::default(), None, false, deadline, &cancel)
        .unwrap();
    let id = thread_id(&opened).unwrap();
    let session = CodexSession {
        thread_id: Some(id),
        ..Default::default()
    };
    source.turn(&session,json!([{"type":"text","text":"Remember that the requested color is vermilion. Reply OK."}]),None,deadline,&cancel,|_,_|Ok(())).unwrap();
    let mut forked = CodexSession::default();
    fork(command(), id, &mut forked).unwrap();
    assert_ne!(forked.thread_id, Some(id));
    assert_eq!(forked.earlier, 1);
    let start = || {
        agent(
            command(),
            forked.clone(),
            DraftContext {
                draft_path: draft.clone(),
                instructions: String::new(),
                target: Box::new(|| Some("plain".into())),
                summary: None,
            },
        )
        .unwrap()
    };
    let (chat, mut events, _records) = start();
    chat.focus().unwrap();
    assert!(block_on(chat.history()).unwrap().messages.is_empty());
    assert!(!block_on(chat.available_models()).unwrap().is_empty());
    block_on(chat.prompt(Content::text(
        "Replace the entire draft with the requested color, one lowercase word. Reply Done.",
    )))
    .unwrap();
    loop {
        let event = block_on(events.next()).unwrap();
        eprintln!("{event:?}");
        if matches!(event, ChatEvent::RunSettled { .. }) {
            break;
        }
    }
    assert_eq!(std::fs::read_to_string(&draft).unwrap().trim(), "vermilion");
    drop(chat);
    let (chat, mut events, _) = start();
    let history = block_on(chat.history()).unwrap();
    eprintln!("{history:?}");
    assert_eq!(history.messages.len(), 2);
    let selection = Selection {
        command: command(),
        session: forked.clone(),
        fresh: false,
        descriptor: dir.path().join("meta.json"),
    };
    let mut result = None;
    Box::new(selection)
        .start(dir.path())
        .unwrap()
        .run(
            "Reply with only the requested color in uppercase as plain text.",
            Duration::from_secs(90),
            &cancel,
            &mut |event| {
                if let Event::Done(Ok(text)) = event {
                    result = text;
                }
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(result.unwrap().trim(), "VERMILION");
    assert_eq!(block_on(chat.history()).unwrap().messages.len(), 2);
    block_on(chat.prompt(Content::text(
        "Append the word sky after the color with one space between them. No punctuation.",
    )))
    .unwrap();
    while !matches!(
        block_on(events.next()).unwrap(),
        ChatEvent::RunSettled { .. }
    ) {}
    assert_eq!(
        std::fs::read_to_string(&draft).unwrap().trim(),
        "vermilion sky"
    );
    let original = source
        .call(
            "thread/read",
            json!({"threadId":id,"includeTurns":true}),
            deadline,
            &cancel,
        )
        .unwrap();
    assert_eq!(original["thread"]["turns"].as_array().unwrap().len(), 1);
}
#[cfg(unix)]
fn fake(dir: &Path, sandbox: &str, edit: &str) -> Command {
    let mut command = Command::new("sh");
    command.current_dir(dir).args(["-ec",r#"
        read -r init
        echo '{"id":1,"result":{}}'
        read -r initialized
        read -r open
        printf '%s\n' "$open" >> requests
        printf '{"id":2,"result":{"thread":{"id":"01940000-0000-7000-8000-000000000001"},"sandbox":{"type":"%s"},"model":"test"}}\n' "$SANDBOX"
        read -r turn
        printf '%s\n' "$turn" >> requests
        if [ -n "$EDIT" ]; then printf '%s' "$EDIT" > draft.md; fi
        cat <<'END'
{"id":3,"result":{"turn":{"id":"a"}}}
{"method":"item/completed","params":{"turnId":"a","item":{"type":"agentMessage","text":"{\"message\":\"done\",\"draft\":\"after\"}"}}}
{"method":"turn/completed","params":{"turn":{"id":"a","status":"completed"}}}
END
    "#]).env("SANDBOX",sandbox).env("EDIT",edit);
    command
}

#[cfg(unix)]
#[test]
fn only_a_read_only_turn_can_replace_an_unchanged_draft() {
    for (sandbox, edit, expected) in [
        ("readOnly", "", "after"),
        ("readOnly", "manual", "manual"),
        ("workspaceWrite", "", "before"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let draft = dir.path().join("draft.md");
        std::fs::write(&draft, "before").unwrap();
        let context = DraftContext {
            draft_path: draft.clone(),
            instructions: String::new(),
            target: Box::new(|| None),
            summary: Some("summary".into()),
        };
        let (agent, mut events, _) =
            agent(fake(dir.path(), sandbox, edit), Default::default(), context).unwrap();
        block_on(agent.prompt(Content::text("Change it"))).unwrap();
        let mut wrote = false;
        loop {
            match block_on(events.next()).unwrap() {
                ChatEvent::ToolFinished { draft_write, .. } => wrote = draft_write,
                ChatEvent::RunSettled { .. } => break,
                _ => {}
            }
        }
        assert_eq!(std::fs::read_to_string(draft).unwrap(), expected);
        assert_eq!(wrote, expected == "after");
        let requests = std::fs::read_to_string(dir.path().join("requests")).unwrap();
        let rows: Vec<Value> = requests
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(rows[0]["params"]["sandbox"], "read-only");
        assert_eq!(rows[0]["params"]["approvalPolicy"], "never");
        if sandbox == "readOnly" {
            assert!(requests.contains("summary"));
            assert!(requests.contains("before"));
            assert_eq!(rows[1]["params"]["environments"], json!([]));
        } else {
            assert_eq!(rows.len(), 1);
        }
    }
}
