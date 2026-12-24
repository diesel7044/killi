use super::*;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

async fn concurrent_stub(hold: Duration) -> (String, Arc<AtomicUsize>, Arc<AtomicUsize>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let live = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let peak_out = peak.clone();
    let live_out = live.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let live = live.clone();
            let peak = peak.clone();
            tokio::spawn(async move {
                live.fetch_add(1, Ordering::SeqCst);
                peak.fetch_max(live.load(Ordering::SeqCst), Ordering::SeqCst);
                let mut buffer = Vec::new();
                let mut chunk = [0u8; 4096];
                loop {
                    if buffer.windows(4).any(|w| w == b"\r\n\r\n") {
                        break;
                    }
                    match socket.read(&mut chunk).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => buffer.extend_from_slice(&chunk[..n]),
                    }
                }
                tokio::time::sleep(hold).await;
                let body = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n{}",
                    sse("done Status: ready", "stop")
                );
                let _ = socket.write_all(body.as_bytes()).await;
                let _ = socket.shutdown().await;
                live.fetch_sub(1, Ordering::SeqCst);
            });
        }
    });
    (url, peak_out, live_out)
}

#[tokio::test(flavor = "current_thread")]
async fn a_swarm_runs_swarm_parallel_members_at_once() {
    let (url, peak, live_out) = concurrent_stub(Duration::from_millis(300)).await;
    let mut agent = idle_agent("swarm-parallel", Controls::default(), Rc::new(|_| {}));
    agent.client = Rc::new(test_client_at("primary", &url));
    Rc::make_mut(&mut agent.client).model.api_key = "swarm-parallel-only".into();
    agent
        .push(json!({"role": "system", "content": "sys"}))
        .unwrap();
    let items: Vec<String> = (1..=12).map(|n| n.to_string()).collect();
    let call = ToolCall {
        extra_content: None,
        id: "s1".into(),
        name: "agent_swarm".into(),
        arguments: json!({
            "type": "general",
            "prompt_template": "Do {{item}}.",
            "items": items
        })
        .to_string(),
    };
    allow_delegation(&mut agent);
    agent.set_swarm_parallel(32);
    let output = agent.run_swarm("s1", &call).await;
    assert!(!output.is_error, "{}", output.text);
    assert_eq!(live_out.load(Ordering::SeqCst), 0, "every member ended");
    assert_eq!(
        peak.load(Ordering::SeqCst),
        8,
        "the first swarm starts at 8 per key"
    );
    agent.set_swarm_parallel(32);
    let mut second = call.clone();
    second.id = "s2".into();
    let output = agent.run_swarm("s2", &second).await;
    assert!(!output.is_error, "{}", output.text);
    assert!(
        peak.load(Ordering::SeqCst) >= 10,
        "clean replies grow the parallel workers, got {}",
        peak.load(Ordering::SeqCst)
    );
}

const GO_USAGE_LIMIT: &str = r#"{"type":"error","error":{"type":"GoUsageLimitError","message":"OpenCode Go usage limit reached (monthly, resets in 14d 23h). To keep going now, turn on Use balance"}}"#;
const RANK_REQUIRED: &str = r#"{"error":{"message":"rank_required"}}"#;

fn status(body: &str, line: &str) -> String {
    format!(
        "HTTP/1.1 {line}\r\ncontent-type: application/json\r\nretry-after: 0\r\nconnection: close\r\n\r\n{body}"
    )
}

fn good(text: &str) -> String {
    ok(&sse(text, "stop"))
}

async fn canned_stub(replies: Vec<String>) -> (String, Arc<AtomicUsize>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let hits = Arc::new(AtomicUsize::new(0));
    let seen = hits.clone();
    tokio::spawn(async move {
        let mut n = 0;
        while let Ok((mut socket, _)) = listener.accept().await {
            let reply = replies
                .get(n)
                .unwrap_or_else(|| replies.last().unwrap())
                .clone();
            n += 1;
            seen.fetch_add(1, Ordering::SeqCst);
            let mut buffer = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                if let Some(end) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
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
                    Ok(size) => buffer.extend_from_slice(&chunk[..size]),
                }
            }
            let _ = socket.write_all(reply.as_bytes()).await;
            let _ = socket.shutdown().await;
        }
    });
    (url, hits)
}

fn agent_with_providers(
    name: &str,
    providers: &[(&str, &str, &str)],
    models: &[(&str, &str, &str)],
    order: &[&str],
    spares: &[&str],
) -> Agent {
    let mut config = crate::config::Config::default();
    for (provider, url, key) in providers {
        config.providers.insert(
            (*provider).into(),
            crate::config::Provider {
                kind: "openai".into(),
                base_url: Some((*url).into()),
                api_key: Some((*key).into()),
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
    }
    for (alias, provider, model) in models {
        config.models.insert(
            (*alias).into(),
            crate::config::Model {
                provider: (*provider).into(),
                model: (*model).into(),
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
    }
    for name in ["general", "search", "code", "private", "long"] {
        config.routes.insert(
            name.into(),
            crate::config::RouteEntry {
                purpose: "p".into(),
                models: order.iter().map(|alias| alias.to_string()).collect(),
                spare: spares.iter().map(|alias| alias.to_string()).collect(),
                effort: None,
                off: false,
            },
        );
    }
    let mut agent = idle_agent(name, Controls::default(), Rc::new(|_| {}));
    agent.client = Rc::new(test_client_at("primary", providers[0].1));
    Rc::make_mut(&mut agent.client).model.api_key = "primary-only".into();
    agent
        .push(json!({"role": "system", "content": "sys"}))
        .unwrap();
    agent.delegation = Rc::new(Delegation::for_session(config));
    agent
}

fn route_agent(
    name: &str,
    models: &[(&str, String, bool)],
    order: &[&str],
    spares: &[&str],
) -> Agent {
    let mut config = crate::config::Config::default();
    config.providers.insert(
        name.into(),
        crate::config::Provider {
            kind: "openai".into(),
            base_url: Some(models[0].1.clone()),
            api_key: Some("k".into()),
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
    for (alias, url, public_only) in models {
        config.models.insert(
            (*alias).into(),
            crate::config::Model {
                provider: name.into(),
                model: alias.rsplit('/').next().unwrap_or(alias).into(),
                max_context_size: None,
                max_output_size: None,
                capabilities: crate::config::ModelCapabilities::default(),
                catalog_capabilities: crate::config::ModelCapabilities::default(),
                protocol: None,
                base_url: Some(url.clone()),
                cache_control: false,
                default_effort: None,
                support_efforts: Vec::new(),
                display_name: None,
                reply_tokens: None,
                slots: None,
                public_only: *public_only,
                rest_until: None,
                compact_at: None,
                summary_tokens: None,
                verbatim_tokens: None,
                after_compact_tokens: None,
            },
        );
    }
    for name in ["general", "search", "code", "private", "long"] {
        config.routes.insert(
            name.into(),
            crate::config::RouteEntry {
                purpose: "p".into(),
                models: order.iter().map(|alias| alias.to_string()).collect(),
                spare: spares.iter().map(|alias| alias.to_string()).collect(),
                effort: None,
                off: false,
            },
        );
    }
    let mut agent = idle_agent(name, Controls::default(), Rc::new(|_| {}));
    agent.client = Rc::new(test_client_at("primary", &models[0].1));
    Rc::make_mut(&mut agent.client).model.api_key = "primary-only".into();
    agent
        .push(json!({"role": "system", "content": "sys"}))
        .unwrap();
    agent.delegation = Rc::new(Delegation::for_session(config));
    agent
}

fn rested_until(alias: &str) -> Option<u64> {
    let path = crate::live::dir().join("resting.json");
    let text = std::fs::read_to_string(&path).ok()?;
    let map: std::collections::HashMap<String, u64> = serde_json::from_str(&text).unwrap();
    map.get(alias).copied()
}

#[tokio::test(flavor = "current_thread")]
async fn a_quota_and_a_forbidden_model_fall_through_to_the_next_candidate() {
    let root = crate::test_temp::TempDir::new("killi-fallback-quota");
    let _home = crate::test_temp::Home::set(root.path());
    let (limited, limited_hits) =
        canned_stub(vec![status(GO_USAGE_LIMIT, "429 Too Many Requests"); 4]).await;
    let (forbidden, forbidden_hits) =
        canned_stub(vec![status(RANK_REQUIRED, "403 Forbidden")]).await;
    let (spare, spare_hits) = canned_stub(vec![good("from the last spare")]).await;
    let models = vec![
        ("test/a", limited, false),
        ("test/b", forbidden, false),
        ("test/c", spare.clone(), false),
    ];
    let mut agent = route_agent(
        "fallback-quota",
        &models,
        &["test/a"],
        &["test/b", "test/c"],
    );
    let job = agent.child("task", None, false, "hi".into(), Some("private"), false);
    let done = crate::agent::subagent::tag(0, job, agent.ctx.clone()).await;
    assert!(!done.output.is_error, "{}", done.output.text);
    assert_eq!(done.output.text, "from the last spare");
    assert_eq!(limited_hits.load(Ordering::SeqCst), 1);
    assert_eq!(forbidden_hits.load(Ordering::SeqCst), 1);
    assert_eq!(spare_hits.load(Ordering::SeqCst), 1);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let quota_until = rested_until("test/a").unwrap();
    assert!(
        (now + 6 * 3_600 - 10..=now + 6 * 3_600 + 10).contains(&quota_until),
        "a named wait of days rests the model for six hours: {quota_until}"
    );
    assert!((now + 3500..=now + 3700).contains(&rested_until("test/b").unwrap()));
    assert!(rested_until("test/c").is_none());
    crate::live::list();
    assert!(
        rested_until("test/a").is_some(),
        "listing the sessions keeps the file"
    );
    let second = agent.child("task", None, false, "hi".into(), Some("private"), false);
    let done = crate::agent::subagent::tag(1, second, agent.ctx.clone()).await;
    assert_eq!(done.output.text, "from the last spare");
    assert_eq!(
        limited_hits.load(Ordering::SeqCst),
        1,
        "no request to the rested model"
    );
    assert_eq!(
        forbidden_hits.load(Ordering::SeqCst),
        1,
        "no request to the rested model"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn a_swarm_continues_when_the_first_model_hits_a_limit() {
    let root = crate::test_temp::TempDir::new("killi-fallback-swarm");
    let _home = crate::test_temp::Home::set(root.path());
    let (limited, limited_hits) =
        canned_stub(vec![status(GO_USAGE_LIMIT, "429 Too Many Requests"); 8]).await;
    let (spare, spare_hits) = canned_stub(vec![good("spare done")]).await;
    let models = vec![
        ("test/a", limited, false),
        ("test/b", spare.clone(), false),
        ("test/c", spare.clone(), false),
        ("test/d", spare.clone(), false),
    ];
    let mut agent = route_agent(
        "fallback-swarm",
        &models,
        &["test/a"],
        &["test/b", "test/c", "test/d"],
    );
    let call = ToolCall {
        extra_content: None,
        id: "s1".into(),
        name: "agent_swarm".into(),
        arguments: json!({
            "type": "general",
            "prompt_template": "Do {{item}}.",
            "items": ["1", "2", "3"]
        })
        .to_string(),
    };
    let output = agent.run_swarm("s1", &call).await;
    assert!(!output.is_error, "{}", output.text);
    assert!(!output.text.contains("Not run"), "{}", output.text);
    assert_eq!(
        output.text.matches("spare done").count(),
        3,
        "{}",
        output.text
    );
    assert!((1..=3).contains(&limited_hits.load(Ordering::SeqCst)));
    assert_eq!(spare_hits.load(Ordering::SeqCst), 3);
}

#[tokio::test(flavor = "current_thread")]
async fn private_data_never_goes_to_a_public_only_candidate() {
    let root = crate::test_temp::TempDir::new("killi-fallback-private");
    let _home = crate::test_temp::Home::set(root.path());
    let (limited, _) = canned_stub(vec![status(GO_USAGE_LIMIT, "429 Too Many Requests"); 4]).await;
    let (public, public_hits) = canned_stub(vec![good("public answer")]).await;
    let (safe, safe_hits) = canned_stub(vec![good("private answer")]).await;
    let models = vec![
        ("test/a", limited, false),
        ("pub/b", public, true),
        ("test/c", safe, false),
    ];
    let mut agent = route_agent(
        "fallback-private",
        &models,
        &["test/a"],
        &["pub/b", "test/c"],
    );
    let job = agent.child("task", None, false, "hi".into(), Some("private"), true);
    let done = crate::agent::subagent::tag(0, job, agent.ctx.clone()).await;
    assert!(!done.output.is_error, "{}", done.output.text);
    assert_eq!(done.output.text, "private answer");
    assert_eq!(public_hits.load(Ordering::SeqCst), 0);
    assert_eq!(safe_hits.load(Ordering::SeqCst), 1);
    assert!(rested_until("pub/b").is_none());
}

#[tokio::test(flavor = "current_thread")]
async fn an_overflow_does_not_fall_back_and_exhaustion_names_every_model() {
    let root = crate::test_temp::TempDir::new("killi-fallback-limits");
    let _home = crate::test_temp::Home::set(root.path());
    let (overflow, overflow_hits) = canned_stub(vec![status(
        r#"{"error":{"message":"This model's maximum context length is 128000 tokens"}}"#,
        "400 Bad Request",
    )])
    .await;
    let (forbidden, forbidden_hits) =
        canned_stub(vec![status(RANK_REQUIRED, "403 Forbidden")]).await;
    let (spare, spare_hits) = canned_stub(vec![good("unused")]).await;
    let models = vec![
        ("test/a", overflow, false),
        ("test/b", forbidden, false),
        ("test/c", spare, false),
    ];
    let mut agent = route_agent(
        "fallback-limits",
        &models,
        &["test/a"],
        &["test/b", "test/c"],
    );
    let job = agent.child("task", None, false, "hi".into(), Some("private"), false);
    let done = crate::agent::subagent::tag(0, job, agent.ctx.clone()).await;
    assert!(done.output.is_error);
    assert!(done.output.text.contains("context"), "{}", done.output.text);
    assert!(overflow_hits.load(Ordering::SeqCst) >= 1);
    assert_eq!(forbidden_hits.load(Ordering::SeqCst), 0);
    assert_eq!(spare_hits.load(Ordering::SeqCst), 0);

    let (bad, bad_hits) = canned_stub(vec![status(RANK_REQUIRED, "403 Forbidden")]).await;
    let mut agent = route_agent(
        "fallback-exhausted",
        &[("test/a", bad, false)],
        &["test/a"],
        &[],
    );
    let job = agent.child("task", None, false, "hi".into(), Some("private"), false);
    let done = crate::agent::subagent::tag(0, job, agent.ctx.clone()).await;
    assert!(done.output.is_error);
    assert_eq!(bad_hits.load(Ordering::SeqCst), 1);
    assert!(
        done.output.text.contains("- test/a:"),
        "{}",
        done.output.text
    );
}

async fn keyed_stub(
    reject_key: &str,
    failure: String,
) -> (String, Arc<AtomicUsize>, Arc<AtomicUsize>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let rejected = Arc::new(AtomicUsize::new(0));
    let accepted = Arc::new(AtomicUsize::new(0));
    let rejected_out = rejected.clone();
    let accepted_out = accepted.clone();
    let reject_key = reject_key.to_string();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut buffer = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                if buffer.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
                match socket.read(&mut chunk).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => buffer.extend_from_slice(&chunk[..n]),
                }
            }
            let head = String::from_utf8_lossy(&buffer).to_ascii_lowercase();
            let reply = if head.contains(&format!("authorization: bearer {reject_key}")) {
                rejected_out.fetch_add(1, Ordering::SeqCst);
                failure.clone()
            } else {
                accepted_out.fetch_add(1, Ordering::SeqCst);
                good("from the other account")
            };
            let _ = socket.write_all(reply.as_bytes()).await;
            let _ = socket.shutdown().await;
        }
    });
    (url, rejected, accepted)
}

#[tokio::test(flavor = "current_thread")]
async fn every_provider_failure_moves_to_the_same_model_on_the_next_provider() {
    let cases: Vec<(&str, String)> = vec![
        (
            "overloaded",
            status(
                r#"{"error":{"message":"overloaded"}}"#,
                "429 Too Many Requests",
            ),
        ),
        ("quota", status(GO_USAGE_LIMIT, "429 Too Many Requests")),
        (
            "unauthorized",
            status(
                r#"{"error":{"message":"invalid api key"}}"#,
                "401 Unauthorized",
            ),
        ),
        ("forbidden", status(RANK_REQUIRED, "403 Forbidden")),
        (
            "not-found",
            status(
                r#"{"error":{"message":"model not found"}}"#,
                "404 Not Found",
            ),
        ),
        (
            "gone",
            status(r#"{"error":{"message":"model withdrawn"}}"#, "410 Gone"),
        ),
        (
            "server-error",
            status(
                r#"{"error":{"message":"internal error"}}"#,
                "500 Internal Server Error",
            ),
        ),
        (
            "unavailable",
            status(
                r#"{"error":{"message":"service unavailable"}}"#,
                "503 Service Unavailable",
            ),
        ),
        ("closed", String::new()),
    ];
    for (label, failure) in cases {
        let root = crate::test_temp::TempDir::new(&format!("killi-fallback-{label}"));
        let _home = crate::test_temp::Home::set(root.path());
        let (one, one_hits) = canned_stub(vec![failure.clone(); 12]).await;
        let (two, two_hits) = canned_stub(vec![failure.clone(); 12]).await;
        let (three, three_hits) = canned_stub(vec![good("from third")]).await;
        let p1 = format!("one-{label}");
        let p2 = format!("two-{label}");
        let p3 = format!("three-{label}");
        let a1 = format!("{p1}/m");
        let a2 = format!("{p2}/m");
        let a3 = format!("{p3}/m");
        crate::config::KeyRing::forget(&p1);
        crate::config::KeyRing::forget(&p2);
        crate::config::KeyRing::forget(&p3);
        let mut agent = agent_with_providers(
            label,
            &[(&p1, &one, "k1"), (&p2, &two, "k2"), (&p3, &three, "k3")],
            &[(&a1, &p1, "m"), (&a2, &p2, "m"), (&a3, &p3, "m")],
            &[&a1],
            &[&a2, &a3],
        );
        let job = agent.child("task", None, false, "hi".into(), Some("private"), false);
        let done = crate::agent::subagent::tag(0, job, agent.ctx.clone()).await;
        assert!(!done.output.is_error, "{label}: {}", done.output.text);
        assert_eq!(done.output.text, "from third", "{label}");
        let h1 = one_hits.load(Ordering::SeqCst);
        let h2 = two_hits.load(Ordering::SeqCst);
        assert!((1..=10).contains(&h1), "{label}: first stub got {h1} hits");
        assert!((1..=10).contains(&h2), "{label}: second stub got {h2} hits");
        assert_eq!(three_hits.load(Ordering::SeqCst), 1, "{label}");
        assert!(rested_until(&a1).is_some(), "{label}");
        assert!(rested_until(&a2).is_some(), "{label}");
        assert!(rested_until(&a3).is_none(), "{label}");
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_missing_or_withdrawn_model_falls_back_even_if_marked_invalid() {
    for status in [404, 410] {
        let error = anyhow::Error::new(ProviderError {
            status: Some(status),
            kind: ErrorKind::Invalid,
            ..Default::default()
        });
        assert!(
            crate::agent::request::provider_fallback(&error).is_some(),
            "HTTP {status} must go on to the next model"
        );
    }
    let bad = anyhow::Error::new(ProviderError {
        status: Some(400),
        kind: ErrorKind::Invalid,
        ..Default::default()
    });
    assert!(crate::agent::request::provider_fallback(&bad).is_none());
}

#[tokio::test(flavor = "current_thread")]
async fn a_real_bad_request_never_moves_to_the_next_provider() {
    let root = crate::test_temp::TempDir::new("killi-fallback-invalid");
    let _home = crate::test_temp::Home::set(root.path());
    let (one, one_hits) = canned_stub(vec![status(
        r#"{"error":{"message":"messages: roles must alternate"}}"#,
        "400 Bad Request",
    )])
    .await;
    let (two, two_hits) = canned_stub(vec![good("unused")]).await;
    let (three, three_hits) = canned_stub(vec![good("unused")]).await;
    crate::config::KeyRing::forget("one-invalid");
    crate::config::KeyRing::forget("two-invalid");
    crate::config::KeyRing::forget("three-invalid");
    let mut agent = agent_with_providers(
        "fallback-invalid",
        &[
            ("one-invalid", &one, "k1"),
            ("two-invalid", &two, "k2"),
            ("three-invalid", &three, "k3"),
        ],
        &[
            ("one-invalid/m", "one-invalid", "m"),
            ("two-invalid/m", "two-invalid", "m"),
            ("three-invalid/m", "three-invalid", "m"),
        ],
        &["one-invalid/m"],
        &["two-invalid/m", "three-invalid/m"],
    );
    let job = agent.child("task", None, false, "hi".into(), Some("private"), false);
    let done = crate::agent::subagent::tag(0, job, agent.ctx.clone()).await;
    assert!(done.output.is_error);
    assert!((1..=3).contains(&one_hits.load(Ordering::SeqCst)));
    assert_eq!(two_hits.load(Ordering::SeqCst), 0);
    assert_eq!(three_hits.load(Ordering::SeqCst), 0);
    assert!(rested_until("one-invalid/m").is_none());
}

#[tokio::test(flavor = "current_thread")]
async fn a_swarm_moves_to_the_next_provider_for_failed_models() {
    let cases: Vec<(&str, String)> = vec![
        (
            "swarm-not-found",
            status(
                r#"{"error":{"message":"model not found"}}"#,
                "404 Not Found",
            ),
        ),
        (
            "swarm-gone",
            status(r#"{"error":{"message":"model withdrawn"}}"#, "410 Gone"),
        ),
        (
            "swarm-overloaded",
            status(
                r#"{"error":{"message":"overloaded"}}"#,
                "429 Too Many Requests",
            ),
        ),
        (
            "swarm-unauthorized",
            status(
                r#"{"error":{"message":"invalid api key"}}"#,
                "401 Unauthorized",
            ),
        ),
        (
            "swarm-server-error",
            status(
                r#"{"error":{"message":"internal error"}}"#,
                "500 Internal Server Error",
            ),
        ),
    ];
    for (label, failure) in cases {
        let root = crate::test_temp::TempDir::new(&format!("killi-{label}"));
        let _home = crate::test_temp::Home::set(root.path());
        let (one, one_hits) = canned_stub(vec![failure; 36]).await;
        let (two, two_hits) = canned_stub(vec![good("swarm ok")]).await;
        let (three, three_hits) = canned_stub(vec![good("swarm ok")]).await;
        let p1 = format!("one-{label}");
        let p2 = format!("two-{label}");
        let p3 = format!("three-{label}");
        let a1 = format!("{p1}/m");
        let a2 = format!("{p2}/m");
        let a3 = format!("{p3}/m");
        crate::config::KeyRing::forget(&p1);
        crate::config::KeyRing::forget(&p2);
        crate::config::KeyRing::forget(&p3);
        let mut agent = agent_with_providers(
            label,
            &[(&p1, &one, "k1"), (&p2, &two, "k2"), (&p3, &three, "k3")],
            &[(&a1, &p1, "m"), (&a2, &p2, "m"), (&a3, &p3, "m")],
            &[&a1],
            &[&a2, &a3],
        );
        let call = ToolCall {
            extra_content: None,
            id: "s1".into(),
            name: "agent_swarm".into(),
            arguments: json!({
                "type": "private",
                "prompt_template": "Do {{item}}.",
                "items": ["1", "2", "3"]
            })
            .to_string(),
        };
        let output = agent.run_swarm("s1", &call).await;
        assert!(!output.is_error, "{label}: {}", output.text);
        assert!(!output.text.contains("Not run"), "{label}: {}", output.text);
        assert_eq!(output.text.matches("swarm ok").count(), 3, "{label}");
        assert!(one_hits.load(Ordering::SeqCst) >= 3, "{label}");
        assert!(one_hits.load(Ordering::SeqCst) <= 30, "{label}");
        assert_eq!(
            two_hits.load(Ordering::SeqCst) + three_hits.load(Ordering::SeqCst),
            3,
            "{label}: one request per member on a working provider"
        );
    }
}

#[tokio::test(flavor = "current_thread")]
async fn two_providers_with_one_base_url_and_different_keys_rest_separately() {
    let root = crate::test_temp::TempDir::new("killi-shared-url");
    let _home = crate::test_temp::Home::set(root.path());
    let (url, one_hits, two_hits) =
        keyed_stub("key-one", status(GO_USAGE_LIMIT, "429 Too Many Requests")).await;
    crate::config::KeyRing::forget("shared-one");
    crate::config::KeyRing::forget("shared-two");
    let mut agent = agent_with_providers(
        "shared-url",
        &[
            ("shared-one", &url, "key-one"),
            ("shared-two", &url, "key-two"),
        ],
        &[
            ("shared-one/m", "shared-one", "m"),
            ("shared-two/m", "shared-two", "m"),
        ],
        &["shared-one/m"],
        &["shared-two/m"],
    );
    let job = agent.child("task", None, false, "hi".into(), Some("private"), false);
    let done = crate::agent::subagent::tag(0, job, agent.ctx.clone()).await;
    assert!(!done.output.is_error, "{}", done.output.text);
    assert_eq!(done.output.text, "from the other account");
    assert_eq!(one_hits.load(Ordering::SeqCst), 1);
    assert_eq!(two_hits.load(Ordering::SeqCst), 1);
    assert!(rested_until("shared-one/m").is_some());
    assert!(rested_until("shared-two/m").is_none());
    let second = agent.child("task", None, false, "hi".into(), Some("private"), false);
    let done = crate::agent::subagent::tag(1, second, agent.ctx.clone()).await;
    assert!(!done.output.is_error, "{}", done.output.text);
    assert_eq!(done.output.text, "from the other account");
    assert_eq!(
        one_hits.load(Ordering::SeqCst),
        1,
        "the rested key stayed rested"
    );
    assert_eq!(two_hits.load(Ordering::SeqCst), 2);
}

#[tokio::test(flavor = "current_thread")]
async fn a_cooldown_on_one_provider_does_not_stop_another_on_the_same_base_url() {
    let root = crate::test_temp::TempDir::new("killi-shared-cooldown");
    let _home = crate::test_temp::Home::set(root.path());
    let (url, one_hits, two_hits) = keyed_stub(
        "key-one",
        status(
            r#"{"error":{"message":"overloaded"}}"#,
            "429 Too Many Requests",
        ),
    )
    .await;
    crate::config::KeyRing::forget("cooldown-one");
    crate::config::KeyRing::forget("cooldown-two");
    let mut agent = agent_with_providers(
        "shared-cooldown",
        &[
            ("cooldown-one", &url, "key-one"),
            ("cooldown-two", &url, "key-two"),
        ],
        &[
            ("cooldown-one/m", "cooldown-one", "m"),
            ("cooldown-two/m", "cooldown-two", "m"),
        ],
        &["cooldown-one/m"],
        &["cooldown-two/m"],
    );
    let job = agent.child("task", None, false, "hi".into(), Some("private"), false);
    let done = crate::agent::subagent::tag(0, job, agent.ctx.clone()).await;
    assert!(!done.output.is_error, "{}", done.output.text);
    assert_eq!(done.output.text, "from the other account");
    assert!((1..=10).contains(&one_hits.load(Ordering::SeqCst)));
    assert_eq!(two_hits.load(Ordering::SeqCst), 1);
    assert!(rested_until("cooldown-one/m").is_some());
    assert!(rested_until("cooldown-two/m").is_none());
}
