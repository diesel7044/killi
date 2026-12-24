use std::sync::Arc;

use super::super::compact::{
    COMPACT_INSTRUCTION, EMPTY_SUMMARY, SUMMARY_NOT_RUN, summary_follow_up, tail_start,
};
use super::*;
use crate::config::room::Room;

async fn compactable(name: &str, times: usize) -> Agent {
    compactable_as(name, "test", times).await
}

async fn compactable_as(name: &str, model: &str, times: usize) -> Agent {
    let url = answering_stub_times("summary", times).await;
    let mut client = test_client_at("primary", &url);
    client.model.model = model.into();
    let mut agent = idle_agent(name, Controls::default(), Rc::new(|_| {}));
    agent
        .push(json!({"role": "system", "content": "sys"}))
        .unwrap();
    agent.client = Rc::new(client);
    agent
        .push(json!({"role": "user", "content": "build it"}))
        .unwrap();
    agent
}

fn with_room(agent: &mut Agent, room: Room) {
    Rc::make_mut(&mut agent.client).model.room = Some(room);
}

fn test_room(compact_at: u64) -> Room {
    Room {
        window: 204_800,
        compact_at,
        summary_tokens: 20_000,
        verbatim_tokens: 16_000,
        user_tokens: 5_000,
        after_compact_tokens: 45_000,
    }
}

fn open_list() -> Value {
    json!({"todos": [
        {"content": "write the parser", "status": "completed"},
        {"content": "test it", "status": "in_progress"},
        {"content": "document it", "status": "pending"},
    ]})
}

fn logged(agent: &Agent, kind: &str) -> Vec<Value> {
    std::fs::read_to_string(&agent.session.log_path)
        .unwrap()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|entry| entry["type"] == kind)
        .collect()
}

fn push_step(agent: &mut Agent, id: &str, result: &str) {
    agent
        .push(json!({"role": "assistant", "content": "", "tool_calls": [{"id": id, "type": "function", "function": {"name": "read", "arguments": format!("{{\"path\":\"{id}\"}}")}}]}))
        .unwrap();
    agent
        .push(json!({"role": "tool", "tool_call_id": id, "content": result}))
        .unwrap();
}

fn reply_with(delta: Value, finish: &str, prompt: u64) -> String {
    format!(
        "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
        json!({"choices": [{"delta": delta, "finish_reason": finish}]}),
        json!({"choices": [], "usage": {"prompt_tokens": prompt, "completion_tokens": 5}}),
    )
}

fn bash_reply(id: &str, prompt: u64) -> String {
    reply_with(
        json!({"reasoning_content": "look first", "tool_calls": [{
            "index": 0, "id": id, "function": {"name": "bash", "arguments": "{}"},
            "extra_content": {"google": {"thought_signature": format!("sig-{id}")}},
        }]}),
        "tool_calls",
        prompt,
    )
}

fn text_reply(text: &str, prompt: u64) -> String {
    reply_with(json!({"content": text}), "stop", prompt)
}

async fn agent_on(name: &str, replies: Vec<String>) -> (Agent, Arc<Mutex<Vec<String>>>) {
    let (url, bodies) = recording_stub(replies).await;
    let mut agent = idle_agent(name, Controls::default(), Rc::new(|_| {}));
    agent
        .push(json!({"role": "system", "content": "sys"}))
        .unwrap();
    agent.client = Rc::new(test_client_at("primary", &url));
    agent
        .push(json!({"role": "user", "content": "build it"}))
        .unwrap();
    (agent, bodies)
}

#[tokio::test(flavor = "current_thread")]
async fn a_compaction_lets_an_identical_call_run_again() {
    let read = call(r#"{"path":"a"}"#);
    let mut agent = compactable("compact-repeats", 1).await;
    for id in ["c1", "c2"] {
        agent
            .finish_call(
                id,
                &read,
                tools::Output::ok("same result"),
                Duration::ZERO,
                None,
            )
            .unwrap();
    }
    assert!(agent.repeat_block(&read).is_some(), "refused before");
    agent.compact(None).await.unwrap();
    assert!(agent.repeat_block(&read).is_none());
    assert!(agent.near_repeats.is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn a_manual_compaction_gets_a_fresh_budget() {
    let mut agent = compactable("manual-budget", 1).await;
    Rc::make_mut(&mut agent.settings).budget.requests = Some(0);
    agent.begin_budget();
    assert!(agent.compact(None).await.is_err());
    Rc::make_mut(&mut agent.settings).budget.requests = Some(1);
    agent.compact_standalone(None).await.unwrap();
    assert!(agent.messages.len() >= 2);
}

#[tokio::test(flavor = "current_thread")]
async fn a_compaction_restates_the_open_task_list_in_its_own_block() {
    let mut agent = compactable("compact-todos", 1).await;
    assert!(!agent.todo_write(&open_list()).is_error);
    agent.compact(None).await.unwrap();
    let block = agent.messages[2]["content"].as_str().unwrap();
    assert!(
        block.starts_with("<system-reminder>") && block.ends_with("</system-reminder>"),
        "{block}"
    );
    assert!(block.contains("2 open:"), "{block}");
    assert!(block.contains("test it"), "{block}");
    assert_eq!(agent.messages.len(), 3);
}

#[tokio::test(flavor = "current_thread")]
async fn a_compaction_with_nothing_held_adds_only_the_recall_instruction() {
    let mut agent = compactable("compact-nothing-held", 1).await;
    let done = json!({"todos": [{"content": "write the parser", "status": "completed"}]});
    assert!(!agent.todo_write(&done).is_error);
    agent.compact(None).await.unwrap();
    assert_eq!(agent.messages.len(), 3, "{:?}", agent.messages);
    assert!(
        agent.messages[2]["content"]
            .as_str()
            .unwrap()
            .contains("`recall` tool")
    );
}

#[test]
fn the_task_note_keeps_each_item_on_one_line_and_cuts_a_long_one() {
    let todos = vec![
        Todo {
            content: format!("first\nline {}", "x".repeat(400)),
            status: "in_progress".into(),
        },
        Todo {
            content: "second".into(),
            status: "pending".into(),
        },
    ];
    let note = tasks_note(&todos).unwrap();
    let lines: Vec<&str> = note.lines().collect();
    assert!(
        lines[1].starts_with("1. [in_progress] first line xxx"),
        "{note}"
    );
    assert!(lines[1].chars().count() <= 220, "{}", lines[1]);
    assert_eq!(lines[2], "2. [pending] second");
}

#[tokio::test(flavor = "current_thread")]
async fn a_compaction_names_the_commands_still_running() {
    let mut agent = compactable("compact-running", 1).await;
    let started = tools::run(
        &agent.ctx,
        "bash",
        json!({"command": "sleep 30", "run_in_background": true}),
        &|| false,
    )
    .await;
    assert!(!started.is_error, "{}", started.text);
    agent.compact(None).await.unwrap();
    let block = agent.messages[2]["content"].as_str().unwrap().to_string();
    agent.stop_tasks();
    assert!(
        block.contains("Still running in the background: task 1 `sleep 30`"),
        "{block}"
    );
    assert!(block.contains("task_stop"), "{block}");
}

#[tokio::test(flavor = "current_thread")]
async fn a_session_resumed_after_a_compaction_keeps_its_task_list() {
    let mut agent = compactable("compact-todos-resume", 1).await;
    assert!(!agent.todo_write(&open_list()).is_error);
    agent.compact(None).await.unwrap();
    let log = std::fs::read_to_string(&agent.session.log_path).unwrap();
    drop(agent);

    let dir = crate::test_temp::TempDir::new("killi-compact-todos-resumed");
    let path = dir.join("session.jsonl");
    std::fs::write(&path, log).unwrap();
    let (locked, report) = Session::resume(&path).unwrap();
    let resumed = Agent::resume_reported(
        test_client(),
        None,
        &dir,
        locked,
        report,
        Vec::new(),
        Settings::default(),
        Controls::default(),
        Rc::new(|_| {}),
        empty_delegation(),
    )
    .unwrap();
    let todos: Vec<(&str, &str)> = resumed
        .todos
        .iter()
        .map(|t| (t.content.as_str(), t.status.as_str()))
        .collect();
    assert_eq!(
        todos,
        [
            ("write the parser", "completed"),
            ("test it", "in_progress"),
            ("document it", "pending"),
        ]
    );
}

#[test]
fn resume_says_which_killi_version_started_the_session() {
    let dir = crate::test_temp::TempDir::new("killi-resume-version");
    let log = dir.join("1-1.jsonl");
    let write = |lines: [Value; 3]| {
        std::fs::write(
            &log,
            lines.iter().map(|l| format!("{l}\n")).collect::<String>(),
        )
        .unwrap();
    };
    let resume = |sink: Sink| {
        let (locked, report) = Session::resume(&log).unwrap();
        Agent::resume_reported(
            test_client(),
            None,
            &dir,
            locked,
            report,
            Vec::new(),
            Settings::default(),
            Controls::default(),
            sink,
            empty_delegation(),
        )
        .unwrap()
    };
    let notices = Rc::new(RefCell::new(Vec::new()));
    let seen = notices.clone();
    let sink: Sink = Rc::new(move |event| {
        if let Event::Notice(notice) = event {
            seen.borrow_mut().push(notice);
        }
    });
    write([
        json!({"type": "session", "id": "1-1", "version": "0.3.0", "model": "test"}),
        json!({"type": "message", "message": {"role": "system", "content": "sys"}}),
        json!({"type": "message", "message": {"role": "user", "content": "hi"}}),
    ]);
    let agent = resume(sink);
    assert!(
        notices
            .borrow()
            .iter()
            .any(|n| n.contains("0.3.0") && n.contains(env!("KILLI_VERSION")))
    );
    drop(agent);

    let quiet = Rc::new(RefCell::new(Vec::new()));
    let seen = quiet.clone();
    let sink: Sink = Rc::new(move |event| {
        if let Event::Notice(notice) = event {
            seen.borrow_mut().push(notice);
        }
    });
    write([
        json!({"type": "session", "id": "1-1", "version": env!("KILLI_VERSION"), "model": "test"}),
        json!({"type": "message", "message": {"role": "system", "content": "sys"}}),
        json!({"type": "message", "message": {"role": "user", "content": "hi"}}),
    ]);
    let agent = resume(sink);
    assert!(quiet.borrow().is_empty());
    drop(agent);
}

#[tokio::test(flavor = "current_thread")]
async fn a_resumed_compacted_session_keeps_its_floor_and_does_not_compact_again() {
    let mut agent = compactable("compact-resume-floor", 1).await;
    for n in 0..6 {
        agent
            .push(json!({"role": "user", "content": format!("{n}: {}", "p".repeat(6_000))}))
            .unwrap();
    }
    with_room(
        &mut agent,
        Room {
            user_tokens: 20_000,
            ..test_room(224_000)
        },
    );
    agent.compact(None).await.unwrap();
    let floor = agent.compact_floor;
    assert!(
        floor > 10_000,
        "the kept requests alone are over the limit: {floor}"
    );
    let log = std::fs::read_to_string(&agent.session.log_path).unwrap();
    assert!(
        log.contains(&format!("\"floor\":{floor}")),
        "the record carries the floor it left: {log}"
    );
    drop(agent);

    let dir = crate::test_temp::TempDir::new("killi-compact-floor-resumed");
    let path = dir.join("session.jsonl");
    std::fs::write(&path, log).unwrap();
    let (locked, report) = Session::resume(&path).unwrap();
    let mut client = test_client();
    client.model.max_output = Some(1_000);
    let mut resumed = Agent::resume_reported(
        client,
        None,
        &dir,
        locked,
        report,
        Vec::new(),
        Settings {
            compact_at: Some(crate::config::CompactAt::Tokens(10_000)),
            ..Settings::default()
        },
        Controls::default(),
        Rc::new(|_| {}),
        empty_delegation(),
    )
    .unwrap();
    assert_eq!(
        resumed.compact_floor, floor,
        "the floor survives the resume"
    );

    resumed.stats.context = floor;
    resumed.accounted_messages = resumed.messages.len();
    assert!(
        !resumed.compaction_due(),
        "the first step doesn't compact the history the log left again"
    );
}

#[test]
fn a_list_set_after_the_compaction_wins_over_the_one_it_recorded() {
    let dir = crate::test_temp::TempDir::new("killi-compact-todos-later");
    let path = dir.join("session.jsonl");
    let later = json!({"todos": [{"content": "ship it", "status": "in_progress"}]});
    let lines = [
        json!({"type": "compaction", "cause": {"context": 9}, "todos": open_list()["todos"], "messages": [
            {"role": "system", "content": "sys"},
            {"role": "user", "content": "summary"},
        ]}),
        json!({"type": "message", "message": {"role": "assistant", "tool_calls": [{"id": "t1", "type": "function", "function": {"name": "todo_write", "arguments": later.to_string()}}]}}),
        json!({"type": "message", "message": {"role": "tool", "tool_call_id": "t1", "content": "Task list updated: 1 open, 0 done."}}),

        json!({"type": "compaction", "cause": {"retracted": 9}, "messages": [
            {"role": "system", "content": "sys"},
            {"role": "user", "content": "summary"},
            {"role": "assistant", "tool_calls": [{"id": "t1", "type": "function", "function": {"name": "todo_write", "arguments": later.to_string()}}]},
            {"role": "tool", "tool_call_id": "t1", "content": "Task list updated: 1 open, 0 done."},
        ]}),
    ]
    .map(|line| line.to_string())
    .join("\n");
    std::fs::write(&path, lines + "\n").unwrap();
    let (locked, report) = Session::resume(&path).unwrap();
    let resumed = Agent::resume_reported(
        test_client(),
        None,
        &dir,
        locked,
        report,
        Vec::new(),
        Settings::default(),
        Controls::default(),
        Rc::new(|_| {}),
        empty_delegation(),
    )
    .unwrap();
    let todos: Vec<&str> = resumed.todos.iter().map(|t| t.content.as_str()).collect();
    assert_eq!(todos, ["ship it"]);
}

#[tokio::test(flavor = "current_thread")]
async fn a_summary_answered_with_a_tool_call_is_asked_again_after_the_calls_result() {
    let (mut agent, bodies) = agent_on(
        "compact-reask-call",
        vec![
            ok(&bash_reply("s1", 100)),
            ok(&text_reply("Goal: ship it", 108)),
        ],
    )
    .await;
    agent.compact(None).await.unwrap();
    let bodies = bodies.lock().unwrap();
    assert_eq!(bodies.len(), 2, "two summary requests");
    let first: Value = serde_json::from_str(&bodies[0]).unwrap();
    let again: Value = serde_json::from_str(&bodies[1]).unwrap();
    let first = first["messages"].as_array().unwrap();
    let again = again["messages"].as_array().unwrap();
    assert_eq!(
        &again[..first.len()],
        &first[..],
        "the same request, so its cached prefix still hits"
    );
    assert_eq!(again.len(), first.len() + 2);
    assert_eq!(again[first.len()]["role"], "assistant");
    assert_eq!(again[first.len()]["reasoning_content"], "look first");
    assert_eq!(again[first.len()]["tool_calls"][0]["id"], "s1");
    assert_eq!(
        again[first.len() + 1],
        json!({"role": "tool", "tool_call_id": "s1", "content": SUMMARY_NOT_RUN})
    );
    assert_eq!(agent.stats.requests, 2);
    assert_eq!(agent.stats.usage.prompt, 208);
    assert!(logged(&agent, "warn").is_empty());
    let summary = agent.messages[1]["content"].as_str().unwrap();
    assert!(summary.contains("Goal: ship it"), "{summary}");
}

#[test]
fn the_follow_up_carries_the_reply_as_the_history_would_store_it() {
    let request = vec![
        json!({"role": "system", "content": "sys"}),
        json!({"role": "user", "content": COMPACT_INSTRUCTION}),
    ];
    let reply = Reply {
        reasoning_items: vec![
            json!({"type": "thinking", "thinking": "hm", "signature": "sig"}),
            json!({"type": "reasoning", "encrypted_content": "blob"}),
        ],
        tool_calls: vec![
            ToolCall {
                id: String::new(),
                name: "bash".into(),
                arguments: "{\"command\":\"ls\"}".into(),
                extra_content: Some(json!({"google": {"thought_signature": "s"}})),
            },
            ToolCall {
                id: "c2".into(),
                name: "read".into(),
                arguments: "{}".into(),
                extra_content: None,
            },
        ],
        ..Default::default()
    };
    let again = summary_follow_up(&request, &reply);
    assert_eq!(&again[..request.len()], &request[..]);
    assert_eq!(again.len(), request.len() + 3);
    let stored = &again[request.len()];
    assert_eq!(stored["role"], "assistant");
    assert_eq!(
        stored["reasoning_items"],
        json!([
            {"type": "thinking", "thinking": "hm", "signature": "sig"},
            {"type": "reasoning", "encrypted_content": "blob"},
        ])
    );
    assert!(stored.get("content").is_none());
    let calls = stored["tool_calls"].as_array().unwrap();
    assert_eq!(calls[0]["id"], "call_1");
    assert_eq!(
        calls[0]["extra_content"],
        json!({"google": {"thought_signature": "s"}})
    );
    assert_eq!(calls[0]["function"]["arguments"], "{\"command\":\"ls\"}");
    assert!(calls[1].get("extra_content").is_none());
    assert_eq!(
        &again[request.len() + 1..],
        &[
            json!({"role": "tool", "tool_call_id": "call_1", "content": SUMMARY_NOT_RUN}),
            json!({"role": "tool", "tool_call_id": "c2", "content": SUMMARY_NOT_RUN}),
        ]
    );
}

#[tokio::test(flavor = "current_thread")]
async fn a_summary_answered_with_tool_calls_twice_keeps_the_former_context_and_says_so() {
    let (mut agent, bodies) = agent_on(
        "compact-reask-twice",
        vec![ok(&bash_reply("s1", 100)), ok(&bash_reply("s2", 111))],
    )
    .await;
    let before = agent.messages.to_vec();
    agent.compact_with(None, CompactMode::Full).await.unwrap();
    assert_eq!(bodies.lock().unwrap().len(), 2);
    let warns = logged(&agent, "warn");
    assert_eq!(warns.len(), 1, "{warns:?}");
    assert!(
        warns[0]["message"]
            .as_str()
            .unwrap()
            .starts_with("Compaction: the model called bash instead of writing a summary")
    );
    assert_eq!(agent.messages[0], before[0], "system prompt stays");
    assert!(
        agent.messages[1]["content"]
            .as_str()
            .unwrap()
            .contains("`recall` tool")
    );
    assert!(
        agent.messages[1]["content"]
            .as_str()
            .unwrap()
            .contains("build it")
    );
    assert_eq!(
        logged(&agent, "compaction").len(),
        1,
        "only the failed rebuild was logged"
    );
    assert_eq!(agent.failed_summaries, 1);
}

#[tokio::test(flavor = "current_thread")]
async fn an_empty_or_reasoning_only_summary_is_asked_again_with_a_reminder() {
    let empty = reply_with(json!({"content": ""}), "length", 100);
    let reasoned = reply_with(json!({"reasoning_content": "only thinking"}), "length", 100);
    for (name, first) in [
        ("compact-reask-empty", empty),
        ("compact-reask-reasoned", reasoned),
    ] {
        let (mut agent, bodies) = agent_on(
            name,
            vec![ok(&first), ok(&text_reply("Goal: ship it", 108))],
        )
        .await;
        agent.compact(None).await.unwrap();
        let bodies = bodies.lock().unwrap();
        assert_eq!(bodies.len(), 2, "{name}");
        let again: Value = serde_json::from_str(&bodies[1]).unwrap();
        let again = again["messages"].as_array().unwrap();
        assert_eq!(again[again.len() - 2]["role"], "assistant");
        assert_eq!(
            again.last().unwrap(),
            &json!({"role": "user", "content": EMPTY_SUMMARY})
        );
        assert_eq!(agent.stats.requests, 2, "{name}");
        assert!(
            agent.messages[1]["content"]
                .as_str()
                .unwrap()
                .contains("Goal: ship it"),
            "{name}"
        );
    }
}

#[tokio::test(flavor = "current_thread")]
async fn automatic_compaction_starts_when_context_reaches_compact_at() {
    let notices = Rc::new(RefCell::new(Vec::new()));
    let seen = notices.clone();
    let sink: Sink = Rc::new(move |event| {
        if let Event::Notice(note) = event {
            seen.borrow_mut().push(note);
        }
    });
    let (mut agent, bodies) =
        agent_on("compact-auto", vec![ok(&text_reply("Auto summary", 100))]).await;
    agent.sink = sink;
    let room = test_room(10_000);
    with_room(&mut agent, room);
    agent.stats.context = 9_000;
    assert!(!agent.compaction_due());
    agent.stats.context = 10_000;
    assert!(agent.compaction_due());
    agent.before_request().await.unwrap();
    assert_eq!(bodies.lock().unwrap().len(), 1, "one summary request");
    assert!(
        agent.messages[1]["content"]
            .as_str()
            .unwrap()
            .contains("Auto summary")
    );
    assert!(
        notices
            .borrow()
            .iter()
            .any(|n| n.contains("Compacted") && n.contains("tokens in")),
        "{:?}",
        notices.borrow()
    );
}

#[tokio::test(flavor = "current_thread")]
async fn a_summary_request_reuses_the_whole_history_and_trims_only_what_cannot_fit() {
    let (mut agent, bodies) = agent_on("compact-trim", vec![ok(&text_reply("Short", 100))]).await;
    agent.tools = Rc::new(crate::tools::definitions());
    let room = Room {
        window: 4_000 + estimate_tokens(&agent.tools),
        compact_at: 2_000,
        summary_tokens: 1_000,
        verbatim_tokens: 1_000,
        user_tokens: 500,
        after_compact_tokens: 2_000,
    };
    with_room(&mut agent, room);
    let whole_len = agent.messages.len();
    push_step(&mut agent, "new", &"z".repeat(20_000));
    agent.compact(None).await.unwrap();
    let bodies = bodies.lock().unwrap();
    let body: Value = serde_json::from_str(&bodies[0]).unwrap();
    let messages = body["messages"].as_array().unwrap();
    assert_eq!(messages[0], json!({"role": "system", "content": "sys"}));
    assert_eq!(messages[1]["content"], "build it");
    assert_eq!(messages.last().unwrap()["content"], COMPACT_INSTRUCTION);
    assert!(
        messages.len() < whole_len + 2,
        "the huge newest step was left out of the summary request: {}",
        messages.len()
    );
    assert!(
        !messages
            .iter()
            .any(|m| m["content"].as_str().is_some_and(|t| t.len() > 10_000))
    );
    assert_eq!(
        body["tools"].as_array().unwrap().len(),
        agent.tools.len(),
        "the same tool list"
    );
    let summary = agent.messages[1]["content"].as_str().unwrap();
    let block = agent.messages[2]["content"].as_str().unwrap();
    assert!(block.contains("The user's earlier messages:"), "{block}");
    assert!(
        agent.messages[3..]
            .iter()
            .any(|m| m["content"].as_str().is_some_and(|t| t.len() > 10_000)),
        "the newest step stays word for word"
    );
    assert!(summary.contains("`recall` tool"), "{summary}");
}

#[tokio::test(flavor = "current_thread")]
async fn a_full_context_is_summarized_whole_and_keeps_16_000_real_tokens() {
    let (mut agent, bodies) = agent_on("compact-full", vec![ok(&text_reply("Whole", 100))]).await;
    with_room(&mut agent, test_room(168_000));
    for n in 0..84 {
        push_step(&mut agent, &format!("s{n}"), &"word ".repeat(1_600));
    }
    agent.accounted_messages = agent.messages.len();
    agent.stats.context = estimate_tokens(&agent.messages) / 2;
    let whole = agent.messages.len();
    assert!(agent.stats.context > 168_000, "{}", agent.stats.context);
    assert!(agent.compaction_due());
    agent.before_request().await.unwrap();
    let body: Value = serde_json::from_str(&bodies.lock().unwrap()[0]).unwrap();
    assert_eq!(
        body["messages"].as_array().unwrap().len(),
        whole + 1,
        "every message is in the summary request"
    );
    let kept: Vec<Value> = agent
        .messages
        .iter()
        .skip_while(|m| m["role"] != "assistant")
        .cloned()
        .collect();
    let real = estimate_tokens(&kept) / 2;
    assert!(
        (13_000..=16_500).contains(&real),
        "{real} tokens stay word for word"
    );
    let after = logged(&agent, "compaction")[0]["cause"]["after"]
        .as_u64()
        .unwrap();
    assert!(after < 45_000, "{after}");
}

#[tokio::test(flavor = "current_thread")]
async fn a_full_summary_and_the_kept_parts_stay_within_45_000() {
    let (mut agent, _bodies) = agent_on(
        "compact-fits",
        vec![ok(&text_reply(&"s".repeat(40_000), 100))],
    )
    .await;
    with_room(&mut agent, test_room(168_000));
    for n in 0..84 {
        push_step(&mut agent, &format!("s{n}"), &"word ".repeat(1_600));
    }
    agent.accounted_messages = agent.messages.len();
    agent.stats.context = estimate_tokens(&agent.messages);
    assert!(agent.compaction_due());
    agent.before_request().await.unwrap();
    let after = logged(&agent, "compaction")[0]["cause"]["after"]
        .as_u64()
        .unwrap();
    assert!(after <= 45_000, "{after}");
}

#[tokio::test(flavor = "current_thread")]
async fn the_newest_step_stays_word_for_word_over_the_verbatim_budget() {
    let mut agent = compactable("compact-newest", 1).await;
    push_step(&mut agent, "old", &"o".repeat(30_000));
    push_step(&mut agent, "new", &"n".repeat(60_000));
    with_room(
        &mut agent,
        Room {
            verbatim_tokens: 1,
            ..test_room(100_000)
        },
    );
    agent.compact(None).await.unwrap();
    let last = agent.messages.last().unwrap();
    assert_eq!(last["role"], "tool");
    assert!(
        last["content"].as_str().unwrap().starts_with("nnnn"),
        "{last}"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn the_requests_killi_keeps_come_back_in_order_after_a_compaction() {
    let mut agent = compactable("compact-requests", 2).await;
    agent
        .push(json!({"role": "user", "content": "<system-reminder>Today is Monday.</system-reminder>\n\nthen test it\n\n<system-reminder>File a.rs</system-reminder>"}))
        .unwrap();
    assert_eq!(agent.user_prompts(), ["build it", "then test it"]);
    agent.compact(None).await.unwrap();
    assert_eq!(
        agent.user_prompts(),
        ["build it", "then test it"],
        "the summary is no prompt"
    );
    agent.compact(None).await.unwrap();
    assert_eq!(
        agent.user_prompts(),
        ["build it", "then test it"],
        "nor after a second one"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn a_kept_command_shows_its_result_and_not_the_machine_label() {
    let mut agent = compactable("compact-label", 1).await;
    let command = json!({"command": "uname -r"}).to_string();
    agent
        .push(json!({"role": "assistant", "content": "", "tool_calls": [{"id": "u", "type": "function", "function": {"name": "bash", "arguments": command}}]}))
        .unwrap();
    agent
        .push(json!({"role": "tool", "tool_call_id": "u", "content": "[box | linux]\n6.18.2"}))
        .unwrap();
    push_step(&mut agent, "after", "ok");
    with_room(
        &mut agent,
        Room {
            verbatim_tokens: 1,
            ..test_room(100_000)
        },
    );
    agent.compact(None).await.unwrap();
    let block = agent.messages[2]["content"].as_str().unwrap();
    assert!(
        block.contains("bash uname -r | [Command finished] | 6.18.2"),
        "{block}"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn three_failed_summaries_stop_automatic_compaction_but_manual_compact_still_works() {
    let empty = reply_with(json!({"content": ""}), "length", 100);
    let (mut agent, _bodies) = agent_on(
        "compact-stop",
        vec![
            ok(&empty),
            ok(&empty),
            ok(&empty),
            ok(&empty),
            ok(&empty),
            ok(&empty),
            ok(&text_reply("Manual summary", 100)),
        ],
    )
    .await;
    for _ in 0..3 {
        agent.compact_with(None, CompactMode::Full).await.unwrap();
    }
    assert_eq!(agent.failed_summaries, 3);
    assert!(agent.auto_compaction_stopped);
    assert!(!agent.compaction_due(), "automatic compaction stopped");
    let compaction = logged(&agent, "compaction").last().unwrap().clone();
    assert!(compaction["cause"]["failed"].is_string(), "{compaction}");
    agent.compact(None).await.unwrap();
    assert_eq!(agent.failed_summaries, 0);
    assert!(!agent.auto_compaction_stopped);
    assert!(
        agent.messages[1]["content"]
            .as_str()
            .unwrap()
            .contains("Manual summary")
    );
}

#[tokio::test(flavor = "current_thread")]
async fn a_failed_summary_keeps_the_former_summary_blocks_and_newest_messages() {
    let empty = reply_with(json!({"content": ""}), "length", 100);
    let (mut agent, _) = agent_on(
        "compact-failed-former",
        vec![
            ok(&text_reply("First summary", 100)),
            ok(&empty),
            ok(&empty),
        ],
    )
    .await;
    push_step(&mut agent, "new", "1\tbeta");
    agent.compact(None).await.unwrap();
    let first = agent.messages.clone();
    assert!(
        first[1]["content"]
            .as_str()
            .unwrap()
            .contains("First summary")
    );
    agent.compact_with(None, CompactMode::Full).await.unwrap();
    assert_eq!(agent.messages[1], first[1], "the former summary stays");
    assert_eq!(agent.messages[2], first[2], "killi's own block stays");
    assert_eq!(
        agent.messages[3..],
        first[3..],
        "the newest messages stay word for word"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn message_numbers_survive_compaction_and_resume() {
    let mut agent = compactable("compact-numbers", 1).await;
    for id in ["a", "b", "c", "d", "e", "f", "g", "h"] {
        push_step(&mut agent, id, "1\tx");
    }
    let before = agent.message_numbers.clone();
    assert_eq!(before.len(), agent.messages.len());
    agent.compact(None).await.unwrap();
    let log = std::fs::read_to_string(&agent.session.log_path).unwrap();
    assert!(log.contains("\"message_numbers\""), "{log}");
    assert_eq!(agent.message_numbers.len(), agent.messages.len());
    assert_eq!(agent.message_numbers[0], before[0]);
    assert_eq!(
        *agent.message_numbers.last().unwrap(),
        *before.last().unwrap()
    );
    let first_new = agent.message_numbers[1];
    let last_number = *agent.message_numbers.last().unwrap();
    drop(agent);

    let dir = crate::test_temp::TempDir::new("killi-compact-numbers-resumed");
    let path = dir.join("session.jsonl");
    std::fs::write(&path, log).unwrap();
    let (locked, report) = Session::resume(&path).unwrap();
    let resumed = Agent::resume_reported(
        test_client(),
        None,
        &dir,
        locked,
        report,
        Vec::new(),
        Settings::default(),
        Controls::default(),
        Rc::new(|_| {}),
        empty_delegation(),
    )
    .unwrap();
    let all = crate::session::numbered_messages(&path).unwrap();
    assert!(all.contains_key(&first_new));
    assert!(all.contains_key(&last_number));
    assert!(resumed.message_numbers.iter().all(|n| all.contains_key(n)));
    assert!(resumed.next_message_number > last_number);
    let recalled = crate::session::recall(&path, before[1], 1).unwrap();
    assert!(recalled.contains("build it"), "{recalled}");
}

#[tokio::test(flavor = "current_thread")]
async fn a_tool_result_over_10000_tokens_is_spilled_whole_with_its_path() {
    let mut agent = compactable("compact-spill", 1).await;
    let big = "x".repeat(50_000);
    let read = call(r#"{"path":"big"}"#);
    agent
        .finish_call(
            "c1",
            &read,
            tools::Output::ok(big.clone()),
            Duration::ZERO,
            None,
        )
        .unwrap();
    let stored = agent.messages.last().unwrap()["content"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        stored.starts_with(&"x".repeat(6_000)),
        "keeps the beginning"
    );
    assert!(stored.ends_with(&"x".repeat(2_000)), "keeps the end");
    assert!(
        stored.contains("of 50000 characters"),
        "reports the full length"
    );
    let path = stored
        .split_once("the full result is saved at ")
        .unwrap()
        .1
        .split_once(". Read it")
        .unwrap()
        .0;
    assert!(
        std::fs::read_to_string(path).unwrap() == big,
        "saves the whole result"
    );
    assert!(Path::new(path).starts_with(&agent.session.dir), "{path}");
}

fn empty_delegation() -> Rc<Delegation> {
    Rc::new(Delegation::for_session(crate::config::Config::default()))
}

#[tokio::test(flavor = "current_thread")]
async fn a_summary_uses_off_when_offered_and_its_lowest_level_otherwise() {
    let (mut agent, bodies) = agent_on(
        "compact-thinking-off",
        vec![ok(&text_reply("Off summary", 100))],
    )
    .await;
    Rc::make_mut(&mut agent.client).model.levels = crate::config::levels::local_ladder();
    with_room(&mut agent, test_room(100_000));
    agent.compact(None).await.unwrap();
    let body: Value = serde_json::from_str(&bodies.lock().unwrap()[0]).unwrap();
    assert!(
        body["reasoning_effort"].is_null() || body["reasoning_effort"] == "off",
        "{body}"
    );
    assert_eq!(body["max_tokens"], 20_000, "{body}");

    let (mut agent, bodies) = agent_on(
        "compact-thinking-lowest",
        vec![ok(&text_reply("Low summary", 100))],
    )
    .await;
    let mut levels = crate::config::levels::local_ladder();
    levels.retain(|level| level.id != "off");
    Rc::make_mut(&mut agent.client).model.levels = levels;
    with_room(&mut agent, test_room(100_000));
    agent.compact(None).await.unwrap();
    let body: Value = serde_json::from_str(&bodies.lock().unwrap()[0]).unwrap();
    assert_eq!(body["reasoning_effort"], "minimal", "{body}");
    assert_eq!(body["reasoning_budget_tokens"], 625, "{body}");
    assert_eq!(body["max_tokens"], 20_000, "{body}");
}

#[tokio::test(flavor = "current_thread")]
async fn all_tool_results_of_one_step_stay_under_25000_tokens() {
    let mut agent = compactable("compact-step-cap", 1).await;
    agent.result_cap_override = Some(1_000_000);
    let read = call(r#"{"path":"big"}"#);
    for id in ["c1", "c2", "c3"] {
        agent
            .finish_call(
                id,
                &read,
                tools::Output::ok("y".repeat(36_000)),
                Duration::ZERO,
                None,
            )
            .unwrap();
    }
    let stored: Vec<&str> = agent
        .messages
        .iter()
        .filter_map(|m| m["content"].as_str())
        .collect();
    assert!(!stored[2].contains("saved at"), "the first fits on its own");
    assert!(
        !stored[3].contains("saved at"),
        "the second still fits 25,000 tokens"
    );
    assert!(
        stored[4].contains("the full result is saved at"),
        "the third is spilled"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn a_compaction_keeps_the_newest_steps_word_for_word() {
    let mut agent = compactable("compact-tail", 1).await;
    push_step(&mut agent, "old", &"x".repeat(60_000));
    push_step(&mut agent, "mid", "1\talpha");
    push_step(&mut agent, "new", "1\tbeta");
    let before = agent.messages[4..].to_vec();
    agent.compact(None).await.unwrap();
    assert_eq!(
        agent.messages[3..],
        before[..],
        "the two small steps, as they were"
    );
    let kept = agent.messages[2]["content"].as_str().unwrap();
    assert!(kept.contains("read it with the `recall` tool"), "{kept}");
    assert!(kept.contains("<request>\nbuild it\n</request>"), "{kept}");
    assert!(
        agent.compact_floor < 5_000,
        "the step that filled the context is gone: {}",
        agent.compact_floor
    );
}

#[tokio::test(flavor = "current_thread")]
async fn kept_steps_lose_their_signed_thinking_and_nothing_else() {
    let mut agent = compactable_as("compact-tail-thinking", "claude-opus-4-6", 1).await;
    push_step(&mut agent, "old", &"x".repeat(60_000));
    agent
        .push(json!({
            "role": "assistant",
            "content": "",
            "reasoning_content": "why",
            "reasoning_items": [
                {"type": "thinking", "thinking": "hm", "signature": "sig"},
                {"type": "reasoning", "encrypted_content": "blob"},
            ],
            "tool_calls": [{"id": "new", "type": "function", "function": {"name": "read", "arguments": "{}"}, "extra_content": {"google": {"thought_signature": "s"}}}],
        }))
        .unwrap();
    agent
        .push(json!({"role": "tool", "tool_call_id": "new", "content": "1\tbeta"}))
        .unwrap();
    agent
        .push(json!({"role": "assistant", "content": "done", "reasoning_items": [{"type": "redacted_thinking", "data": "d"}]}))
        .unwrap();
    agent.compact(None).await.unwrap();
    let step = &agent.messages[3];
    assert_eq!(
        step["reasoning_items"],
        json!([{"type": "reasoning", "encrypted_content": "blob"}])
    );
    assert_eq!(step["reasoning_content"], "why");
    assert_eq!(
        step["tool_calls"][0]["extra_content"]["google"]["thought_signature"],
        "s"
    );
    assert_eq!(
        agent.messages[5],
        json!({"role": "assistant", "content": "done"}),
        "a list left empty goes with its blocks"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn a_budget_thinking_claude_keeps_the_signed_thinking_in_its_kept_steps() {
    let mut agent = compactable_as(
        "compact-tail-budget-thinking",
        "claude-sonnet-4-5-20250929",
        1,
    )
    .await;
    push_step(&mut agent, "old", &"x".repeat(60_000));
    agent
        .push(json!({
            "role": "assistant",
            "content": "",
            "reasoning_items": [
                {"type": "thinking", "thinking": "hm", "signature": "sig"},
                {"type": "redacted_thinking", "data": "d"},
            ],
            "tool_calls": [{"id": "new", "type": "function", "function": {"name": "read", "arguments": "{}"}}],
        }))
        .unwrap();
    agent
        .push(json!({"role": "tool", "tool_call_id": "new", "content": "1\tbeta"}))
        .unwrap();
    agent.compact(None).await.unwrap();
    assert_eq!(
        agent.messages[3]["reasoning_items"],
        json!([
            {"type": "thinking", "thinking": "hm", "signature": "sig"},
            {"type": "redacted_thinking", "data": "d"},
        ]),
        "a budget-mode Claude is sent the thinking its history was built with"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn an_anthropic_compatible_endpoint_keeps_the_reasoning_in_its_kept_steps() {
    let mut agent = compactable_as("compact-tail-compatible", "kimi-k2-0905-preview", 1).await;
    push_step(&mut agent, "old", &"x".repeat(60_000));
    agent
        .push(json!({
            "role": "assistant",
            "content": "",
            "reasoning_items": [{"type": "thinking", "thinking": "hm"}],
            "tool_calls": [{"id": "new", "type": "function", "function": {"name": "read", "arguments": "{}"}}],
        }))
        .unwrap();
    agent
        .push(json!({"role": "tool", "tool_call_id": "new", "content": "1\tbeta"}))
        .unwrap();
    agent.compact(None).await.unwrap();
    assert_eq!(
        agent.messages[3]["reasoning_items"],
        json!([{"type": "thinking", "thinking": "hm"}]),
        "Kimi is sent the reasoning its history was built with"
    );
}

#[test]
fn the_kept_steps_start_at_a_reply_and_fit_the_budget() {
    let step = |id: &str, size: usize| {
        [
            json!({"role": "assistant", "content": "", "tool_calls": [{"id": id, "type": "function", "function": {"name": "read", "arguments": "{}"}}]}),
            json!({"role": "tool", "tool_call_id": id, "content": "x".repeat(size)}),
        ]
    };
    let mut messages = vec![
        json!({"role": "system", "content": "sys"}),
        json!({"role": "user", "content": "build it"}),
    ];
    messages.extend(step("a", 4_000));
    messages.extend(step("b", 400));
    messages.push(json!({"role": "user", "content": "<system-reminder>note</system-reminder>"}));
    assert_eq!(
        tail_start(&messages, 1_000),
        Some(4),
        "the small step and what follows it"
    );
    assert_eq!(
        tail_start(&messages, 100_000),
        Some(2),
        "never the request itself"
    );
    assert_eq!(
        tail_start(&messages, 100),
        Some(4),
        "the newest step stays even when it doesn't fit"
    );
    messages.push(json!({"role": "assistant", "content": "", "tool_calls": [{"id": "c", "type": "function", "function": {"name": "read", "arguments": "{}"}}]}));
    assert_eq!(
        tail_start(&messages, 100_000),
        None,
        "a call still waits for its result"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn a_small_conversation_keeps_its_steps_word_for_word() {
    let mut agent = compactable("compact-tail-small", 1).await;
    for id in ["a", "b", "c", "d", "e", "f", "g", "h"] {
        push_step(&mut agent, id, &"x".repeat(2_000));
    }
    let steps: Vec<Value> = agent.messages[2..].to_vec();
    agent.compact(None).await.unwrap();
    let kept = &agent.messages[agent.messages.len() - steps.len()..];
    assert_eq!(kept, &steps[..], "a small conversation is not shrunk");
}

#[tokio::test(flavor = "current_thread")]
async fn a_request_too_long_to_keep_whole_is_briefed_with_its_number() {
    let mut agent = compactable("compact-brief", 1).await;
    agent
        .push(json!({"role": "user", "content": format!("the whole document:\n{}", "d".repeat(40_000))}))
        .unwrap();
    agent
        .push(json!({"role": "assistant", "content": "read"}))
        .unwrap();
    agent.compact(None).await.unwrap();
    let kept = agent.messages[2]["content"].as_str().unwrap();
    assert!(
        kept.contains("the whole document: (read in full with recall {\"message\": 3})"),
        "{kept}"
    );
    assert!(!kept.contains(&"d".repeat(100)), "{kept}");
}

fn agent_with_nested_instructions(name: &str) -> (Agent, std::path::PathBuf) {
    let agent = idle_agent(name, Controls::default(), Rc::new(|_| {}));
    let root = agent.ctx.cwd();
    std::fs::create_dir_all(root.join("web/src")).unwrap();
    std::fs::write(root.join("web/AGENTS.md"), "use pnpm").unwrap();
    (agent, root)
}

fn nested_reminders(agent: &Agent) -> usize {
    agent
        .messages
        .iter()
        .filter_map(|m| m["content"].as_str())
        .filter(|text| text.contains("These AGENTS.md files apply"))
        .count()
}

#[tokio::test(flavor = "current_thread")]
async fn a_nested_instruction_file_is_named_again_after_a_compaction() {
    let (mut agent, root) = agent_with_nested_instructions("compact-nested");
    let url = answering_stub_times("summary", 1).await;
    agent
        .push(json!({"role": "system", "content": "sys"}))
        .unwrap();
    agent.client = Rc::new(test_client_at("primary", &url));
    agent
        .push(json!({"role": "user", "content": "build it"}))
        .unwrap();
    agent.instructions.touched(&root.join("web/src/app.ts"));
    agent.before_request().await.unwrap();
    agent.instructions.touched(&root.join("web/src/app.ts"));
    agent.before_request().await.unwrap();
    assert_eq!(nested_reminders(&agent), 1, "named once while in view");

    agent.compact(None).await.unwrap();
    assert_eq!(nested_reminders(&agent), 0, "the summary took it");
    agent.instructions.touched(&root.join("web/src/app.ts"));
    agent.before_request().await.unwrap();
    assert_eq!(nested_reminders(&agent), 1, "{:?}", agent.messages);
}

#[tokio::test(flavor = "current_thread")]
async fn a_fresh_subagent_hears_of_nested_instruction_files_its_parent_already_did() {
    let (mut parent, root) = agent_with_nested_instructions("child-nested");
    parent
        .push(json!({"role": "system", "content": "sys"}))
        .unwrap();
    parent.instructions.touched(&root.join("web/src/app.ts"));
    parent.before_request().await.unwrap();
    assert_eq!(nested_reminders(&parent), 1);
    parent.current_reply = parent.messages.len();

    let mut fresh = parent
        .subagent("fresh", None, false, &Default::default(), None)
        .unwrap();
    fresh.instructions.touched(&root.join("web/src/app.ts"));
    assert_eq!(
        fresh.instructions.take_found().len(),
        1,
        "its history starts at the system prompt"
    );

    let mut fork = parent
        .subagent("fork", None, true, &Default::default(), None)
        .unwrap();
    fork.instructions.touched(&root.join("web/src/app.ts"));
    assert!(
        fork.instructions.take_found().is_empty(),
        "a fork's history holds the parent's reminder"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn a_request_typed_inside_the_kept_steps_is_listed_once() {
    let mut agent = compactable("compact-tail-prompt", 2).await;
    push_step(&mut agent, "old", &"x".repeat(60_000));
    agent
        .push(json!({"role": "assistant", "content": "Built."}))
        .unwrap();
    agent
        .push(json!({"role": "user", "content": "now test it"}))
        .unwrap();
    push_step(&mut agent, "new", "1\tbeta");
    agent.compact(None).await.unwrap();
    let block = agent.messages[2]["content"].as_str().unwrap();
    assert!(
        block.contains("<request>\nbuild it\n</request>") && !block.contains("now test it"),
        "{block}"
    );
    assert!(agent.messages.iter().any(|m| m["content"] == "now test it"));
    assert_eq!(agent.user_prompts(), ["build it", "now test it"]);

    push_step(&mut agent, "big", &"y".repeat(60_000));
    push_step(&mut agent, "last", "ok");
    agent.compact(None).await.unwrap();
    assert_eq!(agent.user_prompts(), ["build it", "now test it"]);
}

#[tokio::test(flavor = "current_thread")]
async fn a_turn_that_outgrows_the_window_twice_compacts_twice() {
    let overflow = "HTTP/1.1 400 Bad Request\r\ncontent-type: application/json\r\nconnection: close\r\n\r\n{\"error\":{\"message\":\"maximum context length exceeded\"}}".to_string();
    let good = |body: String| {
        format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n{body}"
        )
    };
    let call = "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"a\",\"function\":{\"name\":\"todo_write\",\"arguments\":\"{\\\"todos\\\":[]}\"}}]}}]}\n\ndata: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\ndata: [DONE]\n\n";
    let url = serve_raw(vec![
        overflow.clone(),
        good(sse("summary one", "stop")),
        good(call.to_string()),
        overflow,
        good(sse("summary two", "stop")),
        good(sse("Done.", "stop")),
    ])
    .await;
    let mut agent = idle_agent("overflow-twice", Controls::default(), Rc::new(|_| {}));
    agent
        .push(json!({"role": "system", "content": "sys"}))
        .unwrap();
    agent.client = Rc::new(test_client_at("primary", &url));
    let (text, stop) = agent.run("build it", &[]).await.unwrap();
    assert_eq!((text.as_str(), stop), ("Done.", Stop::Completed));
    let summary = agent.messages[1]["content"].as_str().unwrap();
    assert!(summary.contains("summary two"), "{summary}");
}

#[tokio::test(flavor = "current_thread")]
async fn a_prompt_too_big_for_the_window_is_spilled_and_kept() {
    let url = answering_stub_times("summary", 1).await;
    let notices = Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = notices.clone();
    let sink = Rc::new(move |event: Event| {
        if let Event::Notice(text) = event {
            seen.borrow_mut().push(text);
        }
    });
    let mut agent = idle_agent("compact-pending-prompt", Controls::default(), sink);
    agent
        .push(json!({"role": "system", "content": "sys"}))
        .unwrap();
    agent.client = Rc::new(test_client_at("primary", &url));
    with_room(&mut agent, test_room(100_000));
    let big = format!("BEGIN{}END", "z".repeat(540_000));
    agent
        .push(json!({"role": "user", "content": big.clone()}))
        .unwrap();
    agent.compact(None).await.unwrap();
    let sent = agent
        .messages
        .iter()
        .filter_map(|m| m["content"].as_str())
        .find(|text| text.starts_with("BEGIN") && text.ends_with("END"))
        .expect("the beginning and end of the prompt are still sent");
    assert!(
        sent.chars().count() < big.chars().count(),
        "the middle is left out"
    );
    let path = std::fs::read_dir(agent.ctx.spill_dir())
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .find(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("prompt-"))
        })
        .expect("the whole prompt is in one spill file");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), big);
    assert!(sent.contains(path.file_name().unwrap().to_str().unwrap()));
    assert!(
        notices
            .borrow()
            .iter()
            .any(|notice| notice.contains("read")),
        "{:?}",
        notices.borrow()
    );
}
