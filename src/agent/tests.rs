use super::*;

mod background;
mod compaction;
mod crew;
mod ending;
mod memory_fit;
mod session;
#[cfg(target_os = "macos")]
mod skydive;
mod turn;
mod units;

fn call(arguments: &str) -> ToolCall {
    ToolCall {
        extra_content: None,
        id: "c".into(),
        name: "read".into(),
        arguments: arguments.into(),
    }
}

fn test_client() -> Client {
    test_client_at("test", "")
}

pub(super) fn test_client_at(alias: &str, base_url: &str) -> Client {
    let model = crate::config::ResolvedModel {
        alias: alias.into(),
        model: "test".into(),
        display_name: None,
        key_number: None,
        protocol: crate::config::Protocol::OpenAi,
        base_url: base_url.into(),
        api_key: "test-key".into(),
        provider: String::new(),
        keys: None,
        headers: Default::default(),
        tool_names: Default::default(),
        session_header: None,
        ca_file: None,
        max_output: None,
        context_window: None,
        levels: Vec::new(),
        thinking_tokens: None,
        reply_tokens: None,
        slots: None,
        public_only: false,
        room: None,
        capabilities: crate::config::Capabilities::default(),
        thinking: Thinking::Off,
        cache_control: false,
        plan: None,
    };
    Client::upstream(model).unwrap()
}

pub(super) async fn stub_replies(replies: Vec<String>) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        for reply in replies {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buffer = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                if let Some(end) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&buffer[..end]).to_ascii_lowercase();
                    let length = head
                        .lines()
                        .find_map(|line| line.strip_prefix("content-length:"))
                        .and_then(|value| value.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    if buffer.len() >= end + 4 + length {
                        break;
                    }
                }
                match socket.read(&mut chunk).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => buffer.extend_from_slice(&chunk[..n]),
                }
            }
            let body = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n{reply}"
            );
            let _ = socket.write_all(body.as_bytes()).await;
            let _ = socket.shutdown().await;
        }
    });
    url
}

pub(super) async fn recording_stub(
    replies: Vec<String>,
) -> (String, std::sync::Arc<Mutex<Vec<String>>>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let bodies = std::sync::Arc::new(Mutex::new(Vec::new()));
    let seen = bodies.clone();
    tokio::spawn(async move {
        for reply in replies {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let mut buffer = Vec::new();
            let mut chunk = [0u8; 4096];
            let body = loop {
                if let Some(end) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&buffer[..end]).to_ascii_lowercase();
                    let length = head
                        .lines()
                        .find_map(|line| line.strip_prefix("content-length:"))
                        .and_then(|value| value.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    if buffer.len() >= end + 4 + length {
                        break String::from_utf8_lossy(&buffer[end + 4..]).into_owned();
                    }
                }
                match socket.read(&mut chunk).await {
                    Ok(0) | Err(_) => break String::new(),
                    Ok(n) => buffer.extend_from_slice(&chunk[..n]),
                }
            };
            seen.lock().unwrap().push(body);
            let _ = socket.write_all(reply.as_bytes()).await;
            let _ = socket.shutdown().await;
        }
    });
    (url, bodies)
}

pub(super) fn ok(sse_body: &str) -> String {
    format!(
        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n{sse_body}"
    )
}

async fn serve_raw(replies: Vec<String>) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        for reply in replies {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let mut buffer = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                if let Some(end) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&buffer[..end]).to_ascii_lowercase();
                    let length = head
                        .lines()
                        .find_map(|line| line.strip_prefix("content-length:"))
                        .and_then(|value| value.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    if buffer.len() >= end + 4 + length {
                        break;
                    }
                }
                match socket.read(&mut chunk).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => buffer.extend_from_slice(&chunk[..n]),
                }
            }
            let _ = socket.write_all(reply.as_bytes()).await;
            let _ = socket.shutdown().await;
        }
    });
    url
}

pub(super) fn sse(text: &str, finish_reason: &str) -> String {
    format!(
        "data: {{\"choices\":[{{\"delta\":{{\"content\":\"{text}\"}},\"finish_reason\":\"{finish_reason}\"}}]}}\n\ndata: [DONE]\n\n"
    )
}

pub(super) fn allow_delegation(agent: &mut Agent) {
    use crate::config::{Model, Provider, RouteEntry};

    let mut config = crate::config::Config::default();
    config.providers.insert(
        "test".into(),
        Provider {
            kind: "openai".into(),
            base_url: Some(agent.client.model.base_url.clone()),
            api_key: Some(agent.client.model.api_key.clone()),
            api_key_env: None,
            api_keys: Vec::new(),
            api_key_envs: Vec::new(),
            key_pick: None,
            keys: Vec::new(),
            custom_headers: Default::default(),
            tool_names: Default::default(),
            session_header: None,
            ca_file: None,
        },
    );
    config.models.insert(
        "sub-worker".into(),
        Model {
            provider: "test".into(),
            model: format!("{}-sub", agent.client.model.model),
            max_context_size: None,
            max_output_size: None,
            capabilities: crate::config::ModelCapabilities::default(),
            catalog_capabilities: crate::config::ModelCapabilities::default(),
            protocol: None,
            base_url: None,
            cache_control: false,
            default_effort: None,
            support_efforts: Vec::new(),
            display_name: None,
            reply_tokens: None,
            slots: None,
            public_only: false,
            rest_until: None,
            compact_at: None,
            summary_tokens: None,
            verbatim_tokens: None,
            after_compact_tokens: None,
        },
    );
    for name in ["general", "search", "code", "private", "long"] {
        config.routes.insert(
            name.into(),
            RouteEntry {
                purpose: name.into(),
                models: vec!["sub-worker".into()],
                spare: Vec::new(),
                effort: None,
                off: false,
            },
        );
    }
    agent.delegation = Rc::new(Delegation::for_session(config));
}

pub(super) fn idle_agent(name: &str, controls: Controls, sink: Sink) -> Agent {
    let tmp = crate::test_temp::TempDir::new(&format!("killi-{name}"));
    let log = tmp.join("session.jsonl");
    std::fs::write(&log, "").unwrap();
    let mut agent = Agent::assemble(
        test_client(),
        tmp.path(),
        Vec::new(),
        Settings::default(),
        controls,
        sink,
        Session::open(&log).unwrap(),
        Rc::default(),
    );
    agent.persistent_minutes = crate::config::DEFAULT_PERSISTENT_MINUTES;
    agent.instructions = crate::prompt::Instructions::new(tmp.path(), &[], &tmp.join("memory.md"));
    Rc::get_mut(&mut agent.ctx)
        .expect("a fresh agent owns its context")
        .temp = Some(tmp);
    agent
}

pub(crate) async fn unanswered_agent(name: &str, prompt: &str) -> Agent {
    let silent = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut agent = idle_agent(name, Controls::default(), Rc::new(|_| {}));
    Rc::get_mut(&mut agent.client).unwrap().model.base_url =
        format!("http://{}", silent.local_addr().unwrap());
    agent
        .push(json!({"role": "system", "content": "sys"}))
        .unwrap();
    tokio::select! {
        _ = agent.run(prompt, &[]) => panic!("the stub never answers"),
        () = tokio::time::sleep(Duration::from_millis(200)) => {}
    }
    agent
}

async fn rate_limited_stub(attempts: usize, body: &str) -> String {
    let limited = format!(
        "HTTP/1.1 429 Too Many Requests\r\ncontent-type: application/json\r\nretry-after: 0\r\nconnection: close\r\n\r\n{{\"error\":{{\"message\":\"{body}\"}}}}"
    );
    serve_raw(vec![limited; attempts]).await
}

async fn answering_stub(text: &str) -> String {
    answering_stub_times(text, 1).await
}

async fn answering_stub_times(text: &str, times: usize) -> String {
    let good = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n{}",
        sse(text, "stop")
    );
    serve_raw(vec![good; times]).await
}
