use super::*;
use crate::tools::SearchSettings;
use serde_json::Value;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const OK_ONE: &str = "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n\r\n{\"results\":[{\"title\":\"A\",\"url\":\"https://a.test\",\"content\":\"about a\"}]}";
const TOO_MANY: &str =
    "HTTP/1.1 429 Too Many Requests\r\ncontent-type: text/plain\r\n\r\nslow down";
const RETRY_ONE: &str =
    "HTTP/1.1 429 Too Many Requests\r\nretry-after: 1\r\ncontent-type: text/plain\r\n\r\nslow down";
const SERVER_ERROR: &str =
    "HTTP/1.1 500 Internal Server Error\r\ncontent-type: text/plain\r\n\r\nbroken";
const FORBIDDEN: &str = "HTTP/1.1 403 Forbidden\r\ncontent-type: text/plain\r\n\r\nno";

async fn serve(replies: &[&'static str]) -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let hits = Arc::new(AtomicUsize::new(0));
    let counted = hits.clone();
    let replies: Vec<&'static str> = replies.to_vec();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let n = counted.fetch_add(1, Ordering::SeqCst);
            let mut buf = vec![0u8; 4096];
            let _ = socket.read(&mut buf).await;
            let reply = if n < replies.len() {
                replies[n]
            } else {
                replies.last().copied().unwrap_or(OK_ONE)
            };
            let _ = socket.write_all(reply.as_bytes()).await;
        }
    });
    (url, hits)
}

fn instance(base: String) -> Source {
    Source::Searxng { base, key: None }
}

#[test]
fn the_default_chain_is_the_open_sources() {
    let open = vec![
        Source::Keenable(None),
        Source::DuckDuckGo,
        Source::Wikipedia,
    ];
    assert_eq!(super::sources(&SearchSettings::default()).unwrap(), open);
    let auto = SearchSettings {
        provider: "auto".into(),
        ..SearchSettings::default()
    };
    assert_eq!(super::sources(&auto).unwrap(), open);
}

#[test]
fn brave_without_a_key_is_the_page_alone() {
    let brave = SearchSettings {
        provider: "brave".into(),
        ..SearchSettings::default()
    };
    assert_eq!(super::sources(&brave).unwrap(), vec![Source::BravePage]);
}

#[test]
fn a_key_without_a_provider_keeps_the_old_brave_meaning() {
    let legacy = SearchSettings {
        api_key: Some("k".into()),
        ..SearchSettings::default()
    };
    assert_eq!(
        super::sources(&legacy).unwrap()[0],
        Source::BraveApi("k".into())
    );
}

#[test]
fn keyed_providers_are_not_followed_by_the_open_sources() {
    let tavily = SearchSettings {
        provider: "tavily".into(),
        api_key: Some("k".into()),
        ..SearchSettings::default()
    };
    assert_eq!(
        super::sources(&tavily).unwrap(),
        vec![Source::Tavily("k".into())]
    );
    let local = SearchSettings {
        provider: "brave".into(),
        api_key: Some("k".into()),
        url: Some("http://localhost:8888".into()),
    };
    assert_eq!(
        super::sources(&local).unwrap(),
        vec![
            Source::BraveApi("k".into()),
            instance("http://localhost:8888".into())
        ]
    );
}

#[test]
fn reads_results_from_a_duckduckgo_page() {
    let html = r#"<div class="result results_links results_links_deep web-result">
            <h2 class="result__title"><a rel="nofollow" class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fdocs.rs%2Ftokio%2Ffn.spawn_blocking.html&amp;rut=abc">spawn_blocking in tokio</a></h2>
            <a class="result__snippet" href="//duckduckgo.com/l/?uddg=x">Runs a closure <b>on a thread</b> &amp; more</a>
        </div>
        <div class="result">
            <a class="result__a" href="https://example.org/direct">Direct</a>
            <a class="result__snippet">Second hit</a>
        </div>"#;
    let found = super::duckduckgo::page(html, 5);
    assert_eq!(found.len(), 2);
    assert_eq!(found[0].title, "spawn_blocking in tokio");
    assert_eq!(found[0].url, "https://docs.rs/tokio/fn.spawn_blocking.html");
    assert_eq!(found[0].snippet, "Runs a closure on a thread & more");
    assert_eq!(found[1].url, "https://example.org/direct");
}

#[test]
fn wikipedia_speaks_the_language_of_the_script() {
    assert_eq!(super::wikipedia::language("hello rust"), "en");
    assert_eq!(
        super::wikipedia::language("\u{0422}\u{043e}\u{043a}\u{0438}\u{043e}"),
        "ru"
    );
    assert_eq!(
        super::wikipedia::language("\u{3053}\u{3093}\u{306b}\u{3061}\u{306f}"),
        "ja"
    );
    assert_eq!(super::wikipedia::language("\u{6771}\u{4eac}"), "zh");
    assert_eq!(
        super::wikipedia::language("\u{645}\u{631}\u{62d}\u{628}\u{627}"),
        "ar"
    );
}

#[test]
fn reads_results_from_wikipedia_json() {
    let json: Value = serde_json::from_str(
        r#"{"query":{"search":[{"title":"Tokio (software)","snippet":"The <span class=\"searchmatch\">Tokio</span> runtime &quot;rocks&quot;"},{"title":"Move semantics","snippet":"a &amp; b"}]}}"#,
    )
    .unwrap();
    let found = super::wikipedia::hits(&json, "en", 5);
    assert_eq!(found.len(), 2);
    assert_eq!(
        found[0].url,
        "https://en.wikipedia.org/wiki/Tokio_(software)"
    );
    assert_eq!(found[0].snippet, "The Tokio runtime \"rocks\"");
    assert_eq!(found[1].snippet, "a & b");
}

#[tokio::test(flavor = "current_thread")]
async fn a_second_request_to_one_host_waits_a_second() {
    let started = Instant::now();
    super::manners::wait("http://gap.test:1").await;
    super::manners::wait("http://gap.test:1").await;
    assert!(started.elapsed() >= Duration::from_millis(900));
}

#[tokio::test(flavor = "current_thread")]
async fn another_host_does_not_wait() {
    let started = Instant::now();
    super::manners::wait("http://gap-a.test:1").await;
    super::manners::wait("http://gap-b.test:1").await;
    assert!(started.elapsed() < Duration::from_millis(500));
}

#[tokio::test(flavor = "current_thread")]
async fn an_equal_query_comes_from_the_cache() {
    let (url, hits) = serve(&[OK_ONE]).await;
    let chain = [instance(url)];
    let first = super::search_chain(&chain, "cache-probe", 5).await.unwrap();
    let second = super::search_chain(&chain, "cache-probe", 5).await.unwrap();
    assert_eq!(second.len(), first.len());
    assert_eq!(hits.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "current_thread")]
async fn a_refused_source_rests_and_the_next_is_asked() {
    let (refused, refused_hits) = serve(&[TOO_MANY]).await;
    let (open, _) = serve(&[OK_ONE]).await;
    let chain = [instance(refused), instance(open)];
    let found = super::search_chain(&chain, "rest-probe-1", 5)
        .await
        .unwrap();
    assert_eq!(found.len(), 1);
    let again = super::search_chain(&chain, "rest-probe-2", 5)
        .await
        .unwrap();
    assert_eq!(again.len(), 1);
    assert_eq!(
        refused_hits.load(Ordering::SeqCst),
        1,
        "a refused source rests for five minutes"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn retry_after_is_obeyed() {
    let (url, hits) = serve(&[RETRY_ONE, OK_ONE]).await;
    let started = Instant::now();
    let found = super::search_chain(&[instance(url)], "retry-probe", 5)
        .await
        .unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(hits.load(Ordering::SeqCst), 2);
    assert!(started.elapsed() >= Duration::from_millis(900));
}

#[tokio::test(flavor = "current_thread")]
async fn every_source_failing_names_it_and_why() {
    let (broken, _) = serve(&[SERVER_ERROR]).await;
    let (forbidden, _) = serve(&[FORBIDDEN]).await;
    let chain = [instance(broken), instance(forbidden)];
    let err = super::search_chain(&chain, "error-probe", 5)
        .await
        .unwrap_err();
    assert!(err.contains("every source"), "{err}");
    assert!(err.contains("SearXNG: HTTP 500"), "{err}");
    assert!(err.contains("SearXNG: HTTP 403"), "{err}");
    assert!(err.contains("json format"), "{err}");
}

#[tokio::test(flavor = "current_thread")]
async fn parallel_searches_to_one_host_all_succeed() {
    let (url, _) = serve(&[OK_ONE]).await;
    let first = [instance(url.clone())];
    let second = [instance(url)];
    let one = super::search_chain(&first, "parallel-1", 5);
    let two = super::search_chain(&second, "parallel-2", 5);
    let (one, two) = tokio::join!(one, two);
    assert!(one.is_ok(), "{one:?}");
    assert!(two.is_ok(), "{two:?}");
}
