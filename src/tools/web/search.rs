use super::*;

#[path = "search_duckduckgo.rs"]
mod duckduckgo;
#[path = "search_sources.rs"]
mod endpoints;
#[path = "search_manners.rs"]
mod manners;
#[cfg(test)]
#[path = "search_tests.rs"]
mod tests;
#[path = "search_wikipedia.rs"]
mod wikipedia;

#[cfg(test)]
pub(super) use endpoints::keenable;
#[cfg(test)]
pub(super) use endpoints::{brave_page, hits};

const DEFAULT_RESULTS: usize = 8;
const MAX_RESULTS: usize = 20;
pub(super) const MAX_RETRY_AFTER: Duration = Duration::from_secs(10);

pub async fn web_search(ctx: &Context, args: &Value) -> Output {
    let Some(query) = args
        .get("query")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|q| !q.is_empty())
    else {
        return Output::error("web_search needs `query`.");
    };
    let limits = crate::limits::get();
    let max_results = crate::limits::pick(limits.web_search_max_results, MAX_RESULTS);
    let limit = super::uint(args, "limit").map_or_else(
        || crate::limits::pick(limits.web_search_results, DEFAULT_RESULTS).min(max_results),
        |l| {
            usize::try_from(l)
                .unwrap_or(usize::MAX)
                .clamp(1, max_results)
        },
    );
    let settings = ctx.search.borrow().clone();
    let found = match search(&settings, query, limit).await {
        Ok(found) => found,
        Err(e) => return Output::error(e),
    };
    if found.is_empty() {
        return Output::ok(format!("No results for `{query}`."));
    }
    let count = found.len();
    let text = found
        .iter()
        .enumerate()
        .map(|(n, hit)| {
            format!(
                "{}. {}\n   {}\n   {}",
                n + 1,
                hit.title,
                hit.url,
                hit.snippet
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    Output::ok(text).brief(format!(
        "{count} result{}",
        if count == 1 { "" } else { "s" }
    ))
}

#[derive(Debug, Clone)]
pub(super) struct Hit {
    pub(super) title: String,
    pub(super) url: String,
    pub(super) snippet: String,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Source {
    Tavily(String),

    Keenable(Option<String>),
    BraveApi(String),
    BravePage,
    Searxng { base: String, key: Option<String> },
    DuckDuckGo,
    Wikipedia,
}

impl Source {
    fn name(&self) -> &'static str {
        match self {
            Source::Tavily(_) => "Tavily",
            Source::Keenable(_) => "Keenable",
            Source::BraveApi(_) | Source::BravePage => "Brave",
            Source::Searxng { .. } => "SearXNG",
            Source::DuckDuckGo => "DuckDuckGo",
            Source::Wikipedia => "Wikipedia",
        }
    }

    fn keyed(&self) -> bool {
        match self {
            Source::Tavily(_) | Source::BraveApi(_) => true,
            Source::Keenable(key) | Source::Searxng { key, .. } => key.is_some(),
            Source::BravePage | Source::DuckDuckGo | Source::Wikipedia => false,
        }
    }

    fn origin(&self, query: &str) -> String {
        let url = match self {
            Source::Tavily(_) => "https://api.tavily.com",
            Source::Keenable(_) => "https://api.keenable.ai",
            Source::BraveApi(_) => "https://api.search.brave.com",
            Source::BravePage => "https://search.brave.com",
            Source::Searxng { base, .. } => base,
            Source::DuckDuckGo => "https://html.duckduckgo.com",
            Source::Wikipedia => {
                return format!("https://{}.wikipedia.org", wikipedia::language(query));
            }
        };
        origin_of(url)
    }
}

fn origin_of(url: &str) -> String {
    reqwest::Url::parse(url)
        .ok()
        .and_then(|u| {
            let host = u.host_str()?.to_string();
            Some(match u.port() {
                Some(port) => format!("{}://{host}:{port}", u.scheme()),
                None => format!("{}://{host}", u.scheme()),
            })
        })
        .unwrap_or_else(|| url.to_string())
}

pub(super) fn sources(settings: &SearchSettings) -> Result<Vec<Source>, String> {
    let named = settings.provider.trim().to_ascii_lowercase();
    let key = settings.api_key.as_deref().filter(|k| !k.is_empty());
    let provider = if !named.is_empty() {
        named.as_str()
    } else if key.is_some() {
        "brave"
    } else {
        "auto"
    };
    let instance = settings
        .url
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty());
    let mut chain = Vec::new();
    match (provider, key, instance) {
        ("auto", _, _) => {}
        ("tavily", Some(key), _) => chain.push(Source::Tavily(key.to_string())),
        ("tavily", None, _) => {
            return Err("web_search with Tavily needs an API key: set `api_key` or `api_key_env` under [search], or leave the provider unset to search without an account.".into())
        }
        ("keenable", key, _) => chain.push(Source::Keenable(key.map(str::to_string))),
        ("brave", Some(key), _) => chain.push(Source::BraveApi(key.to_string())),
        ("brave", None, _) => chain.push(Source::BravePage),
        ("searxng", _, Some(base)) => chain.push(Source::Searxng {
            base: base.to_string(),
            key: key.map(str::to_string),
        }),
        ("searxng", _, None) => {
            return Err("web_search with SearXNG needs the instance: set `url` under [search].".into())
        }
        (other, _, _) => {
            return Err(format!("Unknown search provider `{other}`; use \"auto\", \"brave\", \"tavily\", \"keenable\" or \"searxng\"."))
        }
    }
    if !matches!(chain.last(), Some(Source::Searxng { .. }))
        && let Some(base) = instance
    {
        chain.push(Source::Searxng {
            base: base.to_string(),
            key: None,
        });
    }
    if provider == "auto" {
        open_sources(&mut chain);
    }
    Ok(chain)
}

fn open_sources(chain: &mut Vec<Source>) {
    if !chain.iter().any(|s| matches!(s, Source::Keenable(_))) {
        chain.push(Source::Keenable(None));
    }
    chain.push(Source::DuckDuckGo);
    chain.push(Source::Wikipedia);
}

pub(super) async fn search(
    settings: &SearchSettings,
    query: &str,
    limit: usize,
) -> Result<Vec<Hit>, String> {
    search_chain(&sources(settings)?, query, limit).await
}

fn cache_key(chain: &[Source], query: &str, limit: usize) -> String {
    let sources: Vec<String> = chain.iter().map(|source| source.origin(query)).collect();
    format!(
        "{limit}\n{}\n{}",
        sources.join(" "),
        query.trim().to_lowercase()
    )
}

pub(super) async fn search_chain(
    chain: &[Source],
    query: &str,
    limit: usize,
) -> Result<Vec<Hit>, String> {
    let key = cache_key(chain, query, limit);
    if let Some(found) = manners::cached(&key) {
        return Ok(found);
    }
    let client = reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|e| format!("Could not create an HTTP client: {e}"))?;
    let mut failures: Vec<String> = Vec::new();
    for source in chain {
        match endpoints::ask(&client, source, query, limit).await {
            Ok(found) if !found.is_empty() => {
                manners::remember(&key, &found);
                return Ok(found);
            }
            Ok(_) => failures.push(format!("{}: no results", source.name())),
            Err(failure) => failures.push(format!("{}: {}", source.name(), failure.said)),
        }
    }
    Err(format!(
        "Search failed on every source ({}).{}",
        failures.join("; "),
        if chain.iter().any(Source::keyed) {
            ""
        } else {
            " Check the connection, try again later, or set a provider with its own key under [search]."
        }
    ))
}

pub(super) fn retryable(error: &str) -> bool {
    [
        "429",
        "500",
        "502",
        "503",
        "504",
        "529",
        "failed:",
        "timed out",
    ]
    .iter()
    .any(|mark| error.contains(mark))
}
