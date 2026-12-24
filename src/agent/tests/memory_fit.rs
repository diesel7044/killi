use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use serde_json::{Value, json};

use super::*;
use crate::config::room::{Room, RoomSettings};
use crate::config::{Level, Thinking};
use crate::test_temp::{Home, TempDir};

fn test_room() -> Room {
    Room::new(204_800, Some(20_000), Some(16_384), RoomSettings::default())
}

fn memory_fit_path() -> PathBuf {
    crate::config::killi_home()
        .join("cache")
        .join("memory-fits.json")
}

struct CleanFits;

impl CleanFits {
    fn new() -> Self {
        crate::config::learned::clear_process_fits();
        Self
    }
}

impl Drop for CleanFits {
    fn drop(&mut self) {
        crate::config::learned::clear_process_fits();
    }
}

fn reply_with_usage(text: &str, prompt: u64) -> String {
    format!(
        "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
        json!({"choices": [{"delta": {"content": text}, "finish_reason": "stop"}]}),
        json!({"choices": [], "usage": {"prompt_tokens": prompt, "completion_tokens": 5}}),
    )
}

#[test]
fn a_fit_moves_the_start_but_never_below_a_quarter_of_itself() {
    let room = test_room();
    assert_eq!(room.compact_at, 168_416);
    assert_eq!(
        super::super::compact::memory_compact_at(room, 147_456),
        123_360
    );
    assert_eq!(
        super::super::compact::memory_compact_at(room, 121_088),
        96_992
    );
    assert_eq!(
        super::super::compact::memory_compact_at(room, 400_000),
        168_416,
        "a fit larger than the window moves nothing"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn a_memory_fit_survives_compaction_and_moves_the_next_start() {
    let dir = TempDir::new("killi-memory-fit-start");
    let _home = Home::set(dir.path());
    let _fits = CleanFits::new();
    let url = serve_raw(vec![ok(&sse("summary", "stop"))]).await;
    let mut agent = idle_agent("memory-fit-start", Controls::default(), Rc::new(|_| {}));
    agent
        .push(json!({"role": "system", "content": "sys"}))
        .unwrap();
    let mut client = test_client_at("primary", &url);
    client.model.context_window = Some(204_800);
    client.model.room = Some(test_room());
    agent.client = Rc::new(client);

    crate::config::learned::remember_fit_at(
        "primary",
        None,
        147_456,
        crate::config::learned::now_secs(),
    );
    agent.stats.context = 130_000;
    agent.accounted_messages = agent.messages.len();
    assert!(agent.compaction_due(), "the fit starts it earlier");

    agent.compact(None).await.unwrap();
    assert_eq!(
        crate::config::learned::lookup_fit("primary", None),
        Some(147_456)
    );
    agent.stats.context = 130_000;
    agent.accounted_messages = agent.messages.len();
    assert!(
        agent.compaction_due(),
        "the fit is kept after the compaction"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn a_larger_success_raises_the_fit_but_a_smaller_one_does_not() {
    let dir = TempDir::new("killi-memory-fit-raise");
    let _home = Home::set(dir.path());
    let _fits = CleanFits::new();
    let url = serve_raw(vec![
        ok(&reply_with_usage("one?", 120_000)),
        ok(&reply_with_usage("two?", 90_000)),
    ])
    .await;
    let mut agent = idle_agent("memory-fit-raise", Controls::default(), Rc::new(|_| {}));
    agent
        .push(json!({"role": "system", "content": "sys"}))
        .unwrap();
    let mut client = test_client_at("primary", &url);
    client.model.context_window = Some(204_800);
    client.model.room = Some(test_room());
    agent.client = Rc::new(client);
    Rc::make_mut(&mut agent.settings).compact_at = Some(crate::config::CompactAt::Tokens(0));
    crate::config::learned::remember_fit("primary", None, 100_000);

    agent.run("hello", &[]).await.unwrap();
    assert_eq!(
        crate::config::learned::lookup_fit("primary", None),
        Some(120_000)
    );
    agent.run("again", &[]).await.unwrap();
    assert_eq!(
        crate::config::learned::lookup_fit("primary", None),
        Some(120_000),
        "a smaller prompt cannot lower it"
    );
}

#[test]
fn a_fit_is_forgotten_after_a_day_without_a_refusal() {
    let dir = TempDir::new("killi-memory-fit-day");
    let _home = Home::set(dir.path());
    let _fits = CleanFits::new();
    let now = crate::config::learned::now_secs();
    crate::config::learned::remember_fit_at("amd/m", Some(1), 147_456, now - 86_400 - 1);
    assert_eq!(
        crate::config::learned::lookup_fit_at("amd/m", Some(1), now),
        None
    );
    crate::config::learned::clear_process_fits();
    crate::config::learned::remember_fit_at("amd/m", Some(1), 147_456, now - 60);
    assert_eq!(
        crate::config::learned::lookup_fit_at("amd/m", Some(1), now),
        Some(147_456)
    );
}

#[tokio::test(flavor = "current_thread")]
async fn the_summary_request_keeps_the_normal_prefix() {
    let dir = TempDir::new("killi-memory-fit-prefix");
    let _home = Home::set(dir.path());
    let _fits = CleanFits::new();
    let (url, bodies) =
        recording_stub(vec![ok(&sse("hi", "stop")), ok(&sse("summary", "stop"))]).await;
    let mut agent = idle_agent("memory-fit-prefix", Controls::default(), Rc::new(|_| {}));
    agent
        .push(json!({"role": "system", "content": "sys"}))
        .unwrap();
    let mut client = test_client_at("primary", &url);
    client.model.levels = vec![
        Level {
            id: "max".into(),
            label: "max".into(),
            thinking_tokens: Some(20_000),
        },
        Level {
            id: "low".into(),
            label: "low".into(),
            thinking_tokens: Some(2_000),
        },
    ];
    client.model.thinking = Thinking::Effort("max".into());
    client.model.thinking_tokens = Some(20_000);
    client.model.room = Some(test_room());
    agent.client = Rc::new(client);

    agent.request(None).await.unwrap();
    agent.compact(None).await.unwrap();

    let bodies = bodies.lock().unwrap();
    assert_eq!(bodies.len(), 2);
    let normal: Value = serde_json::from_str(&bodies[0]).unwrap();
    let summary: Value = serde_json::from_str(&bodies[1]).unwrap();
    let normal_messages = normal["messages"].as_array().unwrap();
    let summary_messages = summary["messages"].as_array().unwrap();
    assert_eq!(
        &summary_messages[..normal_messages.len()],
        &normal_messages[..]
    );
    assert_eq!(summary["tools"], normal["tools"]);
    assert_eq!(summary["model"], normal["model"]);
    assert_eq!(summary_messages[0], normal_messages[0], "the system prompt");
}

#[test]
fn a_summary_at_max_thinking_keeps_its_full_reply_budget() {
    let mut agent = idle_agent("memory-fit-budget", Controls::default(), Rc::new(|_| {}));
    let model = &mut Rc::get_mut(&mut agent.client).unwrap().model;
    model.levels = vec![
        Level {
            id: "max".into(),
            label: "max".into(),
            thinking_tokens: Some(20_000),
        },
        Level {
            id: "low".into(),
            label: "low".into(),
            thinking_tokens: Some(2_000),
        },
    ];
    model.thinking = Thinking::Effort("max".into());
    model.thinking_tokens = Some(20_000);
    let summary = super::super::compact::summary_client(&agent.client, 30_000);
    assert_eq!(summary.model.thinking, Thinking::Effort("low".into()));
    assert_eq!(summary.model.thinking_tokens, Some(2_000));
    assert_eq!(
        summary.model.reply_tokens,
        Some(28_000),
        "the text keeps the whole budget less the lowest thinking, not 1 token"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn a_refusal_in_mid_answer_compacts_and_the_turn_goes_on() {
    let dir = TempDir::new("killi-memory-fit-mid");
    let _home = Home::set(dir.path());
    let _fits = CleanFits::new();
    let refused = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\ndata: {}\n\ndata: {}\n\n",
        json!({"choices": [{"delta": {"content": "Partly"}}]}),
        json!({"error": {"message": "not enough free memory to grow the KV cache: 155648 tokens fit"}}),
    );
    let url = serve_raw(vec![
        refused,
        ok(&sse("summary", "stop")),
        ok(&sse("Done.", "stop")),
        ok(&sse("Done.", "stop")),
    ])
    .await;
    let notices = Rc::new(RefCell::new(Vec::new()));
    let seen = notices.clone();
    let sink: Sink = Rc::new(move |event| {
        if let Event::Notice(text) = event {
            seen.borrow_mut().push(text);
        }
    });
    let mut agent = idle_agent("memory-fit-mid", Controls::default(), sink);
    agent
        .push(json!({"role": "system", "content": "sys"}))
        .unwrap();
    let mut client = test_client_at("primary", &url);
    client.model.keys = Some(crate::config::KeyRing::single("test", "test-key"));
    client.model.context_window = Some(204_800);
    client.model.room = Some(test_room());
    agent.client = Rc::new(client);

    let (text, stop) = agent.run("build it", &[]).await.unwrap();
    assert_eq!((text.as_str(), stop), ("Done.", Stop::Completed));
    assert!(
        notices
            .borrow()
            .iter()
            .any(|note| note
                == "The model's memory held only 155648 tokens; compacting and going on."),
        "{:?}",
        notices.borrow()
    );
    assert_eq!(
        crate::config::learned::fit_for(&agent.client.model),
        Some(155_648)
    );
}

#[test]
fn a_plain_window_refusal_writes_no_memory_fit() {
    let dir = TempDir::new("killi-memory-fit-plain");
    let _home = Home::set(dir.path());
    let _fits = CleanFits::new();
    let mut agent = idle_agent("memory-fit-plain", Controls::default(), Rc::new(|_| {}));
    let error = anyhow::Error::new(ProviderError {
        wait: None,
        status: Some(400),
        kind: ErrorKind::Overflow,
        needs: None,
        fits: None,
        message: "HTTP 400: This model's maximum context length is 131072 tokens".into(),
        attempts: 1,
        advice: String::new(),
    });
    assert!(agent.note_does_not_fit(&error).is_none());
    assert!(!memory_fit_path().exists());
    assert_eq!(crate::config::learned::lookup("test"), Some(131_072));
    crate::limits::set_context_window(None);
}
