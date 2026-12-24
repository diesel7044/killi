use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::OpenOptions;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::config::{Config, ResolvedModel, RouteEntry};
use crate::llm::Client;

pub const NO_ROUTES: &str = "No routes yet: /route. Do this work yourself.";
pub const ROUTE_NOTICE: &str = "no routes yet: /route";

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DelegationConfig {
    pub enabled: Option<bool>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub agents: BTreeMap<String, AgentEntry>,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AgentEntry {
    pub description: Option<String>,
    pub models: Option<Vec<String>>,
    pub model: Option<String>,
    pub pick: Option<String>,
    pub effort: Option<String>,
    pub tools: Option<Vec<String>>,
    pub prompt: Option<String>,
    pub enabled: Option<bool>,
    pub allow_same_model: Option<bool>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AgentType {
    pub name: String,
    pub description: String,
    pub models: Vec<String>,
    pub spare: Vec<String>,
    pub effort: Option<String>,
    pub enabled: bool,
    pub tools: Option<Vec<String>>,
    pub prompt: String,
}

impl AgentType {
    pub fn from_route(name: &str, route: &RouteEntry) -> Self {
        Self {
            name: name.to_string(),
            description: route.purpose.clone(),
            models: route.models.clone(),
            spare: route.spare.clone(),
            effort: route.effort.clone(),
            enabled: !route.off,
            tools: None,
            prompt: String::new(),
        }
    }
}

pub struct LocalGuard {
    key: String,
}

impl Drop for LocalGuard {
    fn drop(&mut self) {
        LOCAL_BUSY.with(|busy| {
            let mut busy = busy.borrow_mut();
            if let Some(count) = busy.get_mut(&self.key) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    busy.remove(&self.key);
                }
            }
        });
    }
}

thread_local! {
    static LOCAL_BUSY: RefCell<HashMap<String, usize>> = RefCell::new(HashMap::new());
}

fn model_key(model: &ResolvedModel) -> String {
    let (alias, _) = crate::config::split_key_suffix(&model.alias);
    format!(
        "{alias}|{}|{}",
        model.model,
        model.base_url.trim_end_matches('/')
    )
}

fn candidate_key(model: &ResolvedModel) -> String {
    format!(
        "{}|{}|{}",
        model.alias_with_key(),
        model.model,
        model.base_url.trim_end_matches('/')
    )
}

pub fn local_guard(model: &ResolvedModel) -> Option<LocalGuard> {
    if model.slots != Some(1) {
        return None;
    }
    let key = model_key(model);
    LOCAL_BUSY.with(|busy| *busy.borrow_mut().entry(key.clone()).or_insert(0) += 1);
    Some(LocalGuard { key })
}

pub fn local_busy(model: &ResolvedModel) -> bool {
    if model.slots != Some(1) {
        return false;
    }
    LOCAL_BUSY.with(|busy| busy.borrow().contains_key(&model_key(model)))
}

pub struct Delegation {
    config: RefCell<Config>,
}

impl Delegation {
    pub fn for_session(config: Config) -> Self {
        crate::llm::pacer::set_parallel_cap(config.agent.swarm_parallel);
        Self {
            config: RefCell::new(config),
        }
    }

    pub fn set_config(&self, config: Config) {
        *self.config.borrow_mut() = config;
    }

    #[cfg(test)]
    pub fn config(&self) -> std::cell::Ref<'_, Config> {
        self.config.borrow()
    }

    pub fn mark_failed(&self, alias: &str, secs: u64) {
        mark_rested(alias, secs);
    }

    pub fn resting(&self, alias: &str) -> bool {
        self.config.borrow().resting(alias).is_some()
    }

    pub fn names(&self) -> Vec<String> {
        self.config
            .borrow()
            .routes
            .iter()
            .filter(|(_, route)| !route.off)
            .map(|(name, _)| name.clone())
            .collect()
    }

    pub fn kind(&self, name: &str) -> Option<AgentType> {
        self.config
            .borrow()
            .routes
            .get(name)
            .filter(|route| !route.off)
            .map(|route| AgentType::from_route(name, route))
    }

    #[cfg(test)]
    pub fn is_offered(&self, name: &str) -> bool {
        self.kind(name).is_some()
    }

    pub fn candidates(
        &self,
        route: &str,
        private_data: bool,
        rested: &HashSet<String>,
        failed: &HashSet<String>,
    ) -> std::result::Result<Vec<Rc<Client>>, String> {
        let config = self.config.borrow();
        let Some(entry) = config.routes.get(route).filter(|route| !route.off) else {
            let names: Vec<&str> = config
                .routes
                .iter()
                .filter(|(_, route)| !route.off)
                .map(|(name, _)| name.as_str())
                .collect();
            return Err(if names.is_empty() {
                NO_ROUTES.into()
            } else {
                format!("No route `{route}`. Routes: {}.", names.join(", "))
            });
        };
        let turn = turn_counter(route) as usize;
        let mut order: Vec<String> = Vec::new();
        if !entry.models.is_empty() {
            let start = turn % entry.models.len();
            for offset in 0..entry.models.len() {
                order.push(entry.models[(start + offset) % entry.models.len()].clone());
            }
        }
        for step in spare_steps(&entry.spare) {
            let start = turn % step.len();
            for offset in 0..step.len() {
                order.push(step[(start + offset) % step.len()].clone());
            }
        }
        if order.is_empty() {
            return Err(format!("Route `{route}` has no models yet: /route."));
        }
        let mut clients = Vec::new();
        let mut seen = HashSet::new();
        let mut blocked_private = false;
        let mut blocked_local = false;
        for alias in &order {
            if config.resting(alias).is_some() {
                continue;
            }
            let mut model = match config.resolve(Some(alias)) {
                Ok(model) => model,
                Err(_) => continue,
            };
            if model.slots == Some(1) && local_busy(&model) {
                blocked_local = true;
                continue;
            }
            if private_data && model.public_only {
                blocked_private = true;
                continue;
            }
            let bare = crate::config::split_key_suffix(&model.alias).0.to_string();
            if rested.contains(alias)
                || rested.contains(&bare)
                || failed.contains(alias)
                || failed.contains(&bare)
            {
                continue;
            }
            if let Some(effort) = &entry.effort {
                model.set_thinking(config.thinking_for_effort(&model.alias, effort));
            }
            let identity = candidate_key(&model);
            if !seen.insert(identity.clone()) {
                continue;
            }
            match Client::for_surface(model, crate::config::Surface::Subagent) {
                Ok(client) => clients.push(Rc::new(client)),
                Err(_) => continue,
            }
        }
        if clients.is_empty() {
            if blocked_private {
                return Err(format!(
                    "Route `{route}` has no model that accepts private data; do this work yourself."
                ));
            }
            if blocked_local {
                return Err(format!(
                    "Route `{route}` has no free model beside this session's own; do this work yourself."
                ));
            }
            return Err(format!(
                "Every model of route `{route}` is resting or failed; do this work yourself."
            ));
        }
        Ok(clients)
    }
}

pub fn tool_definitions(tools: &mut [Value], config: &Config) {
    let list = config
        .routes
        .iter()
        .filter(|(_, route)| !route.off)
        .map(|(name, route)| {
            if route.purpose.is_empty() {
                name.clone()
            } else {
                format!("{name} - {}", route.purpose)
            }
        })
        .collect::<Vec<_>>()
        .join("; ");
    if list.is_empty() {
        return;
    }
    let note = format!(" Routes: {list}");
    for tool in tools.iter_mut() {
        if tool["function"]["name"].as_str() == Some(crate::tools::route::AGENT) {
            let description = tool["function"]["description"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            if !description.contains(" Routes: ") {
                tool["function"]["description"] = json!(format!("{description}{note}"));
            }
        }
    }
}

fn spare_steps(spares: &[String]) -> Vec<Vec<String>> {
    let mut steps: Vec<Vec<String>> = Vec::new();
    for spare in spares {
        let name = model_name(spare);
        match steps.last_mut() {
            Some(step) if model_name(&step[0]) == name => step.push(spare.clone()),
            _ => steps.push(vec![spare.clone()]),
        }
    }
    steps
}

fn model_name(alias: &str) -> &str {
    let (base, _) = crate::config::split_key_suffix(alias);
    base.rsplit_once('/').map_or(base, |(_, name)| name)
}

fn turn_counter(route: &str) -> u64 {
    let dir = crate::live::dir();
    if std::fs::create_dir_all(&dir).is_err() {
        return 0;
    }
    let mut hasher = DefaultHasher::new();
    route.hash(&mut hasher);
    let tag = hasher.finish();
    let lock_path = dir.join(format!("route-{tag:x}.lock"));
    let count_path = dir.join(format!("route-{tag:x}.count"));
    let Ok(lock) = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
    else {
        return 0;
    };
    if lock.lock().is_err() {
        return 0;
    }
    let current = std::fs::read_to_string(&count_path)
        .ok()
        .and_then(|text| text.trim().parse::<u64>().ok())
        .unwrap_or(0);
    let _ = crate::fs_atomic::write(
        &count_path,
        current.wrapping_add(1).to_string().as_bytes(),
        None,
    );
    let _ = lock.unlock();
    current
}

pub fn mark_rested(alias: &str, secs: u64) {
    let dir = crate::live::dir();
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let path = dir.join("resting.json");
    let Ok(lock) = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join("resting.lock"))
    else {
        return;
    };
    if lock.lock().is_err() {
        return;
    }
    let until = now_secs().saturating_add(secs);
    let mut map: HashMap<String, u64> = std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    map.retain(|_, until| *until > now_secs());
    map.insert(alias.to_string(), until);
    if let Ok(text) = serde_json::to_string(&map) {
        let _ = crate::fs_atomic::write(&path, text.as_bytes(), None);
    }
    let _ = lock.unlock();
}

pub fn rested_models() -> HashSet<String> {
    let path = crate::live::dir().join("resting.json");
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<HashMap<String, u64>>(&text).ok())
        .map(|map| {
            let now = now_secs();
            map.into_iter()
                .filter(|(_, until)| *until > now)
                .map(|(alias, _)| alias)
                .collect()
        })
        .unwrap_or_default()
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0)
}

pub fn silence_limit(model: &ResolvedModel) -> Duration {
    if model.slots == Some(1) {
        Duration::from_secs(20 * 60)
    } else {
        Duration::from_secs(5 * 60)
    }
}

pub const DELEGATE_REMINDER: &str = "<system-reminder>Five actions into this request without handing work to a worker. If what remains is a search, a large file, a long log or independent parts, hand it to agent or agent_swarm now. A brief holds the goal, what is known, the files and what to return.</system-reminder>";

pub fn needs_delegation_reminder(messages: &[serde_json::Value], has_routes: bool) -> bool {
    if !has_routes {
        return false;
    }
    let mut own = 0;
    for message in messages.iter().rev() {
        let role = message["role"].as_str().unwrap_or_default();
        if role == "user" {
            let text = message["content"].as_str().unwrap_or_default();
            if text.contains(DELEGATE_REMINDER) {
                return false;
            }
            if !text.starts_with("<system-reminder>") {
                break;
            }
            continue;
        }
        if role == "assistant"
            && let Some(calls) = message["tool_calls"].as_array()
        {
            for call in calls {
                let name = call["function"]["name"].as_str().unwrap_or_default();
                if name == crate::tools::route::AGENT || name == crate::tools::route::AGENT_SWARM {
                    return false;
                }
                own += 1;
            }
        }
    }
    own >= 5
}

impl Default for Delegation {
    fn default() -> Self {
        Self::for_session(Config::default())
    }
}

#[cfg(test)]
mod tests;
