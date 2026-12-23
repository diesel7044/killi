use super::*;
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

const GAP: Duration = Duration::from_secs(1);
const ROBOTS_CAP: usize = 64 * 1024;
pub(super) const TOKEN: &str = "killi";

#[derive(Clone, Default)]
struct Host {
    robots: Option<Robots>,
    last: Option<Instant>,
}

static HOSTS: OnceLock<Mutex<HashMap<String, Host>>> = OnceLock::new();

type Hosts = Mutex<HashMap<String, Host>>;

fn hosts() -> &'static Hosts {
    HOSTS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn lock() -> MutexGuard<'static, HashMap<String, Host>> {
    hosts().lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Clone, Default, PartialEq)]
pub(super) struct Robots {
    blocks: Vec<(Vec<String>, Vec<Rule>)>,
}

#[derive(Clone, PartialEq)]
struct Rule {
    allow: bool,
    path: String,
}

pub(super) fn parse(text: &str) -> Robots {
    let mut blocks: Vec<(Vec<String>, Vec<Rule>)> = Vec::new();
    let mut agents: Vec<String> = Vec::new();
    let mut rules: Vec<Rule> = Vec::new();
    let mut in_rules = false;
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        match key.as_str() {
            "user-agent" => {
                if in_rules {
                    blocks.push((std::mem::take(&mut agents), std::mem::take(&mut rules)));
                    in_rules = false;
                }
                agents.push(value.to_ascii_lowercase());
            }
            "allow" | "disallow" => {
                in_rules = true;
                if !value.is_empty() {
                    rules.push(Rule {
                        allow: key == "allow",
                        path: value.to_string(),
                    });
                }
            }
            _ => {}
        }
    }
    if !agents.is_empty() || !rules.is_empty() {
        blocks.push((agents, rules));
    }
    Robots { blocks }
}

impl Robots {
    pub(super) fn allowed(&self, path: &str, token: &str) -> bool {
        let token = token.to_ascii_lowercase();
        let mut chosen: Option<usize> = None;
        let mut best: Option<(usize, bool)> = None;
        for (agents, rules) in &self.blocks {
            let specificity = agents
                .iter()
                .filter_map(|agent| {
                    if agent == "*" {
                        Some(0)
                    } else if !agent.is_empty() && token.contains(agent.as_str()) {
                        Some(agent.len())
                    } else {
                        None
                    }
                })
                .max();
            let Some(specificity) = specificity else {
                continue;
            };
            if chosen.is_some_and(|c| c > specificity) {
                continue;
            }
            if chosen != Some(specificity) {
                chosen = Some(specificity);
                best = None;
            }
            for rule in rules {
                let Some(length) = rule.matches(path) else {
                    continue;
                };
                match best {
                    Some((known, allow)) if known > length || (known == length && allow) => {}
                    _ => best = Some((length, rule.allow)),
                }
            }
        }
        best.map(|(_, allow)| allow).unwrap_or(true)
    }
}

impl Rule {
    fn matches(&self, path: &str) -> Option<usize> {
        let (pattern, anchored) = match self.path.strip_suffix('$') {
            Some(pattern) => (pattern, true),
            None => (self.path.as_str(), false),
        };
        if pattern.is_empty() {
            return None;
        }
        let mut rest = path;
        let mut first = true;
        for part in pattern.split('*') {
            if part.is_empty() {
                first = false;
                continue;
            }
            if first {
                if !rest.starts_with(part) {
                    return None;
                }
                rest = &rest[part.len()..];
                first = false;
            } else {
                let at = rest.find(part)?;
                rest = &rest[at + part.len()..];
            }
        }
        if anchored && !rest.is_empty() {
            return None;
        }
        Some(pattern.len())
    }
}

pub(super) fn authority(url: &reqwest::Url) -> String {
    match (url.host_str(), url.port()) {
        (Some(host), Some(port)) => format!("{host}:{port}"),
        (Some(host), None) => host.to_string(),
        _ => String::new(),
    }
}

pub(super) async fn refusal(
    client: &reqwest::Client,
    url: &reqwest::Url,
    manners: Manners,
) -> Option<String> {
    let host = authority(url);
    if host.is_empty() {
        return None;
    }
    let known = lock().get(&host).and_then(|h| h.robots.clone());
    let robots = match known {
        Some(robots) => robots,
        None => {
            if manners.throttle {
                wait_turn(&host).await;
            }
            let text = read_robots(client, url).await.unwrap_or_default();
            let robots = parse(&text);
            lock().entry(host.clone()).or_default().robots = Some(robots.clone());
            robots
        }
    };
    let path = match url.query() {
        Some(query) => format!("{}?{}", url.path(), query),
        None => url.path().to_string(),
    };
    if robots.allowed(&path, TOKEN) {
        None
    } else {
        Some(format!(
            "{url} is disallowed by the robots.txt of {host}; use another source, or the site's own feed or API."
        ))
    }
}

async fn read_robots(client: &reqwest::Client, url: &reqwest::Url) -> Option<String> {
    let mut target = url.clone();
    target.set_path("/robots.txt");
    target.set_query(None);
    target.set_fragment(None);
    let response = client
        .get(target)
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let bytes = response.bytes().await.ok()?;
    Some(String::from_utf8_lossy(&bytes[..bytes.len().min(ROBOTS_CAP)]).into_owned())
}

pub(super) fn due(last: Option<Instant>, now: Instant) -> Duration {
    match last {
        Some(last) => GAP.saturating_sub(now.saturating_duration_since(last)),
        None => Duration::ZERO,
    }
}

pub(super) async fn wait_turn(host: &str) {
    let wait = {
        let mut hosts = lock();
        let state = hosts.entry(host.to_string()).or_default();
        let now = Instant::now();
        let wait = due(state.last, now);
        state.last = Some(now + wait);
        wait
    };
    if !wait.is_zero() {
        tokio::time::sleep(wait).await;
    }
}
