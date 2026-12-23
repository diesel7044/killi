use super::*;

#[derive(Debug)]
pub(super) struct Failure {
    pub(super) said: String,
    rest: bool,
    gone: bool,
    retry_after: Option<Duration>,
}

impl Failure {
    fn other(said: String) -> Self {
        Self {
            said,
            rest: false,
            gone: false,
            retry_after: None,
        }
    }

    fn from_status(
        status: reqwest::StatusCode,
        retry_after: Option<Duration>,
        said: String,
    ) -> Self {
        Self {
            said,
            rest: matches!(status.as_u16(), 403 | 429),
            gone: matches!(status.as_u16(), 404 | 410),
            retry_after,
        }
    }
}

fn retry_after(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    let value = headers.get(reqwest::header::RETRY_AFTER)?.to_str().ok()?;
    value.trim().parse::<u64>().ok().map(Duration::from_secs)
}

fn transport(error: reqwest::Error) -> Failure {
    Failure::other(format!("search failed: {error}"))
}

pub(super) async fn ask(
    client: &reqwest::Client,
    source: &Source,
    query: &str,
    limit: usize,
) -> Result<Vec<Hit>, Failure> {
    let origin = source.origin(query);
    let mut attempt = 0;
    loop {
        if manners::gone(&origin) {
            return Err(Failure::other(
                "answered HTTP 404/410 earlier, so it is left out for the rest of the session"
                    .into(),
            ));
        }
        if manners::resting(&origin) {
            return Err(Failure::other(
                "resting after HTTP 429/403, so the next source was asked".into(),
            ));
        }
        manners::wait(&origin).await;
        match search_once(client, source, query, limit).await {
            Ok(found) => return Ok(found),
            Err(failure) if failure.rest => {
                match failure
                    .retry_after
                    .map(|wait| wait.min(MAX_RETRY_AFTER))
                    .filter(|_| attempt == 0)
                {
                    Some(wait) => {
                        manners::hold(&origin, wait);
                        tokio::time::sleep(wait).await;
                        attempt += 1;
                    }
                    None => {
                        manners::rest(&origin);
                        return Err(failure);
                    }
                }
            }
            Err(failure) if failure.gone => {
                manners::leave(&origin);
                return Err(failure);
            }
            Err(failure) if attempt == 0 && retryable(&failure.said) => {
                if let Some(wait) = failure.retry_after.map(|wait| wait.min(MAX_RETRY_AFTER)) {
                    manners::hold(&origin, wait);
                    tokio::time::sleep(wait).await;
                }
                attempt += 1;
            }
            Err(failure) => return Err(failure),
        }
    }
}

async fn search_once(
    client: &reqwest::Client,
    source: &Source,
    query: &str,
    limit: usize,
) -> Result<Vec<Hit>, Failure> {
    match source {
        Source::Tavily(key) => {
            let body = serde_json::json!({"query": query, "max_results": limit});
            let reply = client
                .post("https://api.tavily.com/search")
                .bearer_auth(key)
                .header("content-type", "application/json")
                .body(body.to_string())
                .send()
                .await;
            let json = json_reply(reply).await?;
            Ok(hits(&json["results"], "title", "url", "content", limit))
        }
        Source::Keenable(key) => {
            keenable_failure(client, KEENABLE_API, key.as_deref(), query, limit).await
        }
        Source::BraveApi(key) => {
            let reply = client
                .get("https://api.search.brave.com/res/v1/web/search")
                .header("X-Subscription-Token", key)
                .query(&[("q", query), ("count", &limit.to_string())])
                .send()
                .await;
            let json = json_reply(reply).await?;
            Ok(hits(
                &json["web"]["results"],
                "title",
                "url",
                "description",
                limit,
            ))
        }
        Source::BravePage => {
            let reply = client
                .get("https://search.brave.com/search")
                .query(&[("q", query), ("source", "web")])
                .send()
                .await
                .map_err(transport)?;
            let status = reply.status();
            let retry_after = retry_after(reply.headers());
            let html = reply.text().await.map_err(transport)?;
            let found = brave_page(&html, limit);
            if found.is_empty()
                && (!status.is_success() || html.to_ascii_lowercase().contains("captcha"))
            {
                return Err(Failure::from_status(
                    status,
                    retry_after,
                    format!("turned the search away (HTTP {status})"),
                ));
            }
            Ok(found)
        }
        Source::Searxng { base, key } => {
            let mut request = client
                .get(format!("{}/search", base.trim_end_matches('/')))
                .query(&[("q", query), ("format", "json")]);
            if let Some(key) = key {
                request = request.bearer_auth(key);
            }
            let json = match json_reply(request.send().await).await {
                Ok(json) => json,

                Err(mut failure) if failure.said.contains("403") => {
                    failure.said = format!(
                        "{}. The instance must allow the json format (search.formats in its settings.yml).",
                        failure.said
                    );
                    return Err(failure);
                }
                Err(failure) => return Err(failure),
            };
            Ok(hits(&json["results"], "title", "url", "content", limit))
        }
        Source::DuckDuckGo => {
            let reply = client
                .get("https://html.duckduckgo.com/html/")
                .query(&[("q", query)])
                .send()
                .await
                .map_err(transport)?;
            let status = reply.status();
            let retry_after = retry_after(reply.headers());
            let html = reply.text().await.map_err(transport)?;
            let found = duckduckgo::page(&html, limit);
            if found.is_empty() && html.to_ascii_lowercase().contains("anomaly") {
                return Err(Failure::other("asked for a bot check".into()));
            }
            if found.is_empty() && !status.is_success() {
                return Err(Failure::from_status(
                    status,
                    retry_after,
                    format!("HTTP {status}"),
                ));
            }
            Ok(found)
        }
        Source::Wikipedia => {
            let language = wikipedia::language(query);
            let reply = client
                .get(format!("https://{language}.wikipedia.org/w/api.php"))
                .query(&[
                    ("action", "query"),
                    ("list", "search"),
                    ("srsearch", query),
                    ("srlimit", &limit.to_string()),
                    ("format", "json"),
                    ("utf8", "1"),
                ])
                .send()
                .await;
            let json = json_reply(reply).await?;
            Ok(wikipedia::hits(&json, language, limit))
        }
    }
}

const KEENABLE_API: &str = "https://api.keenable.ai";

#[cfg(test)]
pub(crate) async fn keenable(
    client: &reqwest::Client,
    base: &str,
    key: Option<&str>,
    query: &str,
    limit: usize,
) -> Result<Vec<Hit>, String> {
    keenable_failure(client, base, key, query, limit)
        .await
        .map_err(|failure| failure.said)
}

async fn keenable_failure(
    client: &reqwest::Client,
    base: &str,
    key: Option<&str>,
    query: &str,
    limit: usize,
) -> Result<Vec<Hit>, Failure> {
    let path = if key.is_some() {
        "v1/search"
    } else {
        "v1/search/public"
    };
    let body = serde_json::json!({
        "query": query,
        "max_results": limit,
        "snippet_max_length": 400,
        "disable_cards": true,
    });
    let mut request = client
        .post(format!("{}/{path}", base.trim_end_matches('/')))
        .header("content-type", "application/json")
        .header("X-Keenable-Title", "killi")
        .body(body.to_string());
    if let Some(key) = key {
        request = request.header("X-API-Key", key);
    }
    let json = json_reply(request.send().await).await?;
    Ok(hits(&json["results"], "title", "url", "snippet", limit))
}

async fn json_reply(reply: reqwest::Result<reqwest::Response>) -> Result<Value, Failure> {
    let reply = reply.map_err(transport)?;
    let status = reply.status();
    let retry_after = retry_after(reply.headers());
    let body = reply.text().await.map_err(transport)?;
    if !status.is_success() {
        return Err(Failure::from_status(
            status,
            retry_after,
            format!("HTTP {status}: {}", truncate(&body, 300)),
        ));
    }
    serde_json::from_str(&body)
        .map_err(|e| Failure::other(format!("sent something that isn't JSON: {e}")))
}

pub(crate) fn hits(
    results: &Value,
    title: &str,
    url: &str,
    snippet: &str,
    limit: usize,
) -> Vec<Hit> {
    let text = |item: &Value, key: &str| item[key].as_str().unwrap_or_default().trim().to_string();
    results
        .as_array()
        .into_iter()
        .flatten()
        .filter(|item| item[url].is_string())
        .take(limit)
        .map(|item| Hit {
            title: text(item, title),
            url: text(item, url),
            snippet: truncate(&text(item, snippet), 400).to_string(),
        })
        .collect()
}

pub(crate) fn brave_page(html: &str, limit: usize) -> Vec<Hit> {
    let (link, title, snippet) = (
        Regex::new(r#"<a href="(https?://[^"]+)""#).unwrap(),
        Regex::new(r#"(?s)<div class="title[^"]*"[^>]*>(.*?)</div>"#).unwrap(),
        Regex::new(r#"(?s)<div class="content[^"]*"[^>]*>(.*?)</div>"#).unwrap(),
    );
    html.split(r#"data-type="web""#)
        .skip(1)
        .filter_map(|block| {
            let url = link.captures(block)?[1].to_string();
            let title = plain(&title.captures(block)?[1]);
            let snippet = snippet
                .captures(block)
                .map(|c| plain(&c[1]))
                .unwrap_or_default();
            Some(Hit {
                title,
                url: decode(&url),
                snippet: truncate(&snippet, 400).to_string(),
            })
        })
        .take(limit)
        .collect()
}
