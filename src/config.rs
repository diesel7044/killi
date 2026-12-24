mod anthropic;
mod capability;
mod catalog;
mod command;
mod custom;
mod edit;
mod gemini;
mod grok;
mod guide;
mod import;
mod keys;
mod kimi;
pub(crate) mod learned;
pub mod levels;
mod mimo;
mod minimax;
mod model;
mod models;
mod muse;
pub(crate) mod place;
mod qwen;
mod resolve;
mod rest;
pub(crate) mod room;
mod served;
mod stepfun;
mod unisound;
mod yaml;
mod zai;

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::Result;
use serde::Deserialize;

pub use anthropic::{
    ABOUT as ANTHROPIC_ABOUT, add_named as add_anthropic_named, ours as anthropic_ours,
};
pub use capability::{Capabilities, CapabilityPatch, Feature, ModelCapabilities, Support, Surface};
pub use command::command_guide_if_first;
pub(crate) use command::{confirm, read_line, read_secret, select};
pub use custom::{
    ABOUT as CUSTOM_ABOUT, add as add_custom, name as custom_name, served as custom_served,
    suggested_name as custom_suggested_name,
};
pub use edit::{
    add_provider_key, has_setting, has_setting_in, remove_models, remove_provider_key,
    remove_provider_key_at, remove_route, set_advisor_model, set_agent_number, set_backup_model,
    set_compaction_number, set_image, set_mode, set_model_bool, set_model_effort, set_model_level,
    set_model_number, set_model_public_only, set_plan_mode, set_route, set_search,
    set_swarm_parallel, set_ui_theme, set_verbosity, set_work_folder, valid_route_name,
};
pub use gemini::{ABOUT as GEMINI_ABOUT, add_named as add_gemini_named, ours as gemini_ours};
pub use grok::{
    ABOUT as GROK_ABOUT, BASE_URL as GROK_BASE_URL, add_named as add_grok_named,
    models as grok_models, ours as grok_ours,
};
pub use guide::{init, start_if_missing};
pub use import::import_command;
pub(crate) use keys::{KeyFailure, KeyInfo, KeyPick, KeyRing, KeyRow, KeySource};
pub use levels::{Level, local_ladder};
pub use rest::RestUntil;
pub use room::{Room, RoomSettings};

#[cfg(test)]
pub(crate) use edit::editable_keys;
pub(crate) use edit::{EditableKey, KeyEdit, apply_key_edit};
pub use kimi::{ABOUT as KIMI_ABOUT, add_named as add_kimi_named, ours as kimi_ours};
pub use mimo::{ABOUT as MIMO_ABOUT, add_named as add_mimo_named, ours as mimo_ours};
pub use minimax::{ABOUT as MINIMAX_ABOUT, add_named as add_minimax_named, ours as minimax_ours};
pub use model::{Model, Plan, Protocol, ResolvedModel, Thinking, ThinkingConfig};
pub(crate) use models::kept_models;
pub use models::{Added, Additions, NewModel, add_models};
pub use muse::{
    ABOUT as MUSE_ABOUT, add as add_muse, add_named as add_muse_named, ours as muse_ours,
};
pub use qwen::{ABOUT as QWEN_ABOUT, add_named as add_qwen_named, ours as qwen_ours};
pub(crate) use served::prefetch;
pub use stepfun::{ABOUT as STEPFUN_ABOUT, add_named as add_stepfun_named, ours as stepfun_ours};
pub use unisound::{
    ABOUT as UNISOUND_ABOUT, add_named as add_unisound_named, ours as unisound_ours,
};
pub use zai::{ABOUT as ZAI_ABOUT, add_named as add_zai_named, ours as zai_ours};

use edit::{KEY_FIELDS, set_default_model, with_provider_fields};
use guide::prompt_section;
use models::toml_int;
use yaml::read_yaml;

#[cfg(test)]
use command::{agree, create_command_link, rows, valid_command_name};
#[cfg(test)]
use guide::{starting_config, template};
#[cfg(test)]
use import::{
    import_claude_from, import_codex_from, import_gemini_from, import_omp_from,
    import_opencode_from, import_pi_from,
};
#[cfg(test)]
use models::{with_additions, with_models};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct Config {
    pub default_model: Option<String>,

    pub backup_model: Option<String>,

    pub advisor_model: Option<String>,

    #[serde(default = "orchestrator_by_default")]
    pub advisor_orchestrate: bool,
    #[serde(default)]
    pub providers: BTreeMap<String, Provider>,
    #[serde(default)]
    pub models: BTreeMap<String, Model>,
    #[serde(default)]
    pub thinking: ThinkingConfig,
    #[serde(default)]
    pub agent: AgentConfig,
    #[serde(default)]
    pub work: WorkConfig,
    #[serde(default)]
    pub skills: SkillsConfig,
    #[serde(default)]
    pub delegation: crate::delegation::DelegationConfig,
    #[serde(default)]
    pub hooks: crate::hooks::HooksConfig,
    #[serde(default)]
    pub mcp: McpConfig,
    #[serde(default)]
    pub prompt: PromptConfig,
    #[serde(default)]
    pub ui: UiConfig,
    #[serde(default)]
    pub search: SearchConfig,
    #[serde(default)]
    pub image: ImageConfig,

    #[serde(default)]
    pub models_filter: ModelsFilter,
    #[serde(default)]
    pub compaction: CompactionConfig,
    #[serde(default)]
    pub routes: BTreeMap<String, RouteEntry>,
    #[serde(default)]
    pub limits: crate::limits::Limits,
}

#[derive(Debug, Default, Clone, Deserialize)]
pub struct WorkConfig {
    pub folder: Option<String>,
}

#[derive(Debug, Default, Clone, Deserialize)]
pub struct CompactionConfig {
    pub summary_tokens: Option<u64>,
    pub verbatim_tokens: Option<u64>,
    pub user_tokens: Option<u64>,
    pub after_compact_tokens: Option<u64>,
}

#[derive(Debug, Default, Clone, Deserialize)]
pub struct RouteEntry {
    #[serde(default)]
    pub purpose: String,
    #[serde(default)]
    pub models: Vec<String>,
    #[serde(default, deserialize_with = "one_or_many")]
    pub spare: Vec<String>,
    pub effort: Option<String>,
    #[serde(default)]
    pub off: bool,
}

fn one_or_many<'de, D>(deserializer: D) -> std::result::Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OneOrMany {
        One(String),
        Many(Vec<String>),
    }
    Ok(match OneOrMany::deserialize(deserializer)? {
        OneOrMany::One(one) => vec![one],
        OneOrMany::Many(many) => many,
    })
}

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NamedKey {
    pub name: Option<String>,
    pub key: Option<String>,
    pub key_env: Option<String>,
    #[serde(default)]
    pub off: bool,
}

pub type ModelsFilter = BTreeMap<String, ProviderFilter>;

fn orchestrator_by_default() -> bool {
    true
}

#[derive(Debug, Default, Clone, Deserialize)]
pub struct ProviderFilter {
    #[serde(default)]
    pub include: Vec<String>,
    #[serde(default)]
    pub exclude: Vec<String>,
}

impl ProviderFilter {
    pub fn allows(&self, alias: &str) -> bool {
        let id = alias.split_once('/').map_or(alias, |(_, id)| id);
        !self
            .exclude
            .iter()
            .any(|pattern| matches(pattern, alias, id))
            && (self.include.is_empty()
                || self
                    .include
                    .iter()
                    .any(|pattern| matches(pattern, alias, id)))
    }
}

pub(crate) fn split_key_suffix(alias: &str) -> (&str, Option<usize>) {
    let Some((base, suffix)) = alias.rsplit_once('#') else {
        return (alias, None);
    };
    if suffix.is_empty() || !suffix.bytes().all(|c| c.is_ascii_digit()) {
        return (alias, None);
    }
    match suffix.parse::<usize>() {
        Ok(number) => (base, Some(number)),
        Err(_) => (alias, None),
    }
}

fn matches(pattern: &str, alias: &str, id: &str) -> bool {
    [alias, id]
        .iter()
        .any(|value| match pattern.strip_suffix('*') {
            Some(prefix) => value.starts_with(prefix),
            None => pattern == *value,
        })
}

#[derive(Debug, Default, Clone, Deserialize)]
pub struct SearchConfig {
    pub provider: Option<String>,

    pub url: Option<String>,
    pub api_key: Option<String>,
    pub api_key_env: Option<String>,
}

impl SearchConfig {
    pub fn settings(&self) -> crate::tools::SearchSettings {
        crate::tools::SearchSettings {
            provider: self.provider.clone().unwrap_or_default(),
            url: self.url.clone(),
            api_key: self
                .api_key
                .clone()
                .or_else(|| {
                    self.api_key_env
                        .as_deref()
                        .and_then(|name| std::env::var(name).ok())
                })
                .filter(|key| !key.is_empty()),
        }
    }
}

#[derive(Debug, Default, Clone, Deserialize)]
pub struct ImageConfig {
    pub base_url: Option<String>,

    pub model: Option<String>,
    pub api_key: Option<String>,
    pub api_key_env: Option<String>,

    pub size: Option<String>,
}

impl ImageConfig {
    pub fn settings(&self) -> crate::image::Settings {
        crate::image::Settings {
            base_url: self.base_url.clone().unwrap_or_default(),
            model: self.model.clone().unwrap_or_default(),
            size: self.size.clone().unwrap_or_default(),
            api_key: self
                .api_key
                .clone()
                .or_else(|| {
                    self.api_key_env
                        .as_deref()
                        .and_then(|name| std::env::var(name).ok())
                })
                .filter(|key| !key.is_empty()),
        }
    }
}

#[derive(Debug, Default, Clone, Deserialize)]
pub struct UiConfig {
    pub theme: Option<String>,

    pub fullscreen: Option<bool>,

    pub recap: Option<bool>,
}

#[derive(Debug, Default, Clone, Deserialize)]
pub struct PromptConfig {
    pub system: Option<String>,
}

#[derive(Debug, Default, Clone, Deserialize)]
pub struct McpConfig {
    #[serde(default)]
    pub eager: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompactAt {
    Tokens(u64),
    Percent(u64),
}

impl CompactAt {
    pub fn tokens(self, window: Option<u64>) -> u64 {
        match self {
            CompactAt::Tokens(tokens) => tokens,
            CompactAt::Percent(0) => 0,
            CompactAt::Percent(percent) => window
                .map(|window| {
                    let share =
                        |percent: u64| -> u64 { (window as u128 * percent as u128 / 100) as u64 };
                    share(percent).min(share(85))
                })
                .unwrap_or(DEFAULT_COMPACT_AT),
        }
    }
}

impl<'de> Deserialize<'de> for CompactAt {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;

        impl serde::de::Visitor<'_> for Visitor {
            type Value = CompactAt;

            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                formatter.write_str("a token count or a percentage such as \"80%\"")
            }

            fn visit_u64<E: serde::de::Error>(self, value: u64) -> Result<CompactAt, E> {
                Ok(CompactAt::Tokens(value))
            }

            fn visit_i64<E: serde::de::Error>(self, value: i64) -> Result<CompactAt, E> {
                u64::try_from(value)
                    .map(CompactAt::Tokens)
                    .map_err(|_| E::custom("compact_at must not be negative"))
            }

            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<CompactAt, E> {
                let digits = value.trim().strip_suffix('%').ok_or_else(|| {
                    E::custom("compact_at percentages must end with %, such as \"80%\"")
                })?;
                let percent: u64 = digits.trim().parse().map_err(|_| {
                    E::custom("compact_at percentages must be whole numbers, such as \"80%\"")
                })?;
                if percent > 100 {
                    return Err(E::custom("compact_at percentages must be at most 100%"));
                }
                Ok(CompactAt::Percent(percent))
            }
        }

        deserializer.deserialize_any(Visitor)
    }
}

#[derive(Debug, Default, Clone, Deserialize)]
pub struct AgentConfig {
    pub compact_at: Option<CompactAt>,

    #[serde(default)]
    pub plan_allow: Vec<String>,
    pub plan_mode: Option<bool>,
    pub notify_after: Option<u64>,

    pub notify: Option<bool>,

    pub swarm_parallel: Option<usize>,

    pub subagent_timeout: Option<u64>,

    pub verbosity: Option<crate::verbosity::Verbosity>,

    pub mode: Option<ModeLine>,

    pub peers: Option<bool>,
    pub persistent_minutes: Option<u32>,
    pub max_steps: Option<u32>,

    pub max_steps_interactive: Option<u32>,
    pub global_max_subagents: Option<usize>,

    pub max_turn_seconds: Option<u64>,
    pub max_turn_tokens: Option<u64>,
    pub max_turn_requests: Option<u32>,
    pub max_turn_subagents: Option<usize>,
}

pub(crate) const DEFAULT_MAX_STEPS: u32 = 200;

pub(crate) const DEFAULT_SWARM_PARALLEL: usize = 8;

pub(crate) fn swarm_parallel_or_default(parallel: usize) -> usize {
    if parallel == 0 {
        DEFAULT_SWARM_PARALLEL
    } else {
        parallel
    }
}

pub(crate) const DEFAULT_SUBAGENT_TIMEOUT_MINUTES: u64 = 30;
pub(crate) const DEFAULT_PERSISTENT_MINUTES: u32 = 60;
pub(crate) const DEFAULT_NOTIFY_AFTER_SECONDS: u64 = 10;

pub(crate) const DEFAULT_COMPACT_AT: u64 = 256_000;

pub(crate) const DEFAULT_RECAP: bool = true;

impl AgentConfig {
    pub fn max_steps(&self) -> Option<u32> {
        Some(self.max_steps.unwrap_or(DEFAULT_MAX_STEPS)).filter(|n| *n > 0)
    }

    pub fn max_steps_interactive(&self) -> Option<u32> {
        self.max_steps_interactive.filter(|n| *n > 0)
    }

    pub fn plan_mode_on(&self) -> bool {
        self.plan_mode.unwrap_or(false)
    }

    pub fn peers_on(&self) -> bool {
        self.peers.unwrap_or(true)
    }

    pub fn budget(&self) -> crate::agent::BudgetLimits {
        crate::agent::BudgetLimits {
            time: self
                .max_turn_seconds
                .filter(|n| *n > 0)
                .map(std::time::Duration::from_secs),
            tokens: self.max_turn_tokens.filter(|n| *n > 0),
            requests: self.max_turn_requests.filter(|n| *n > 0),
            subagents: self.max_turn_subagents.filter(|n| *n > 0),
        }
    }

    pub fn verbosity(&self) -> crate::verbosity::Verbosity {
        match (self.verbosity, self.mode) {
            (Some(verbosity), _) => verbosity,
            (None, Some(ModeLine::Legacy(verbosity))) => verbosity,
            _ => Default::default(),
        }
    }

    pub fn mode(&self) -> crate::mode::Mode {
        match self.mode {
            Some(ModeLine::Work(mode)) => mode,
            _ => Default::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModeLine {
    Work(crate::mode::Mode),
    Legacy(crate::verbosity::Verbosity),
}

impl<'de> Deserialize<'de> for ModeLine {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let name = String::deserialize(deserializer)?;
        if let Some(mode) = crate::mode::Mode::parse(&name) {
            return Ok(ModeLine::Work(mode));
        }
        if let Some(verbosity) = crate::verbosity::Verbosity::parse(&name) {
            return Ok(ModeLine::Legacy(verbosity));
        }
        Err(serde::de::Error::custom(format!(
            "unknown mode `{name}`, expected `focus` or `orchestrate`"
        )))
    }
}

#[derive(Debug, Default, Clone, Deserialize)]
pub struct SkillsConfig {
    #[serde(default)]
    pub dirs: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Provider {
    #[serde(rename = "type")]
    pub kind: String,
    pub base_url: Option<String>,
    pub api_key: Option<String>,
    pub api_key_env: Option<String>,
    #[serde(default)]
    pub api_keys: Vec<String>,
    #[serde(default)]
    pub api_key_envs: Vec<String>,
    pub key_pick: Option<KeyPick>,
    #[serde(default)]
    pub keys: Vec<NamedKey>,
    #[serde(default)]
    pub custom_headers: BTreeMap<String, String>,

    #[serde(default)]
    pub tool_names: BTreeMap<String, String>,

    pub session_header: Option<String>,

    pub ca_file: Option<String>,
}

impl Provider {
    pub(crate) fn keyed_entries(&self) -> Vec<(String, KeySource)> {
        let mut out: Vec<(String, KeySource)> = Vec::new();
        let mut push = |key: Option<String>, source: KeySource| {
            if let Some(key) = key
                && !key.trim().is_empty()
                && !out.iter().any(|(known, _)| known == &key)
            {
                out.push((key, source));
            }
        };
        let first = match &self.api_key_env {
            Some(var) => std::env::var(var).ok(),
            None => self.api_key.clone(),
        };
        push(first, KeySource::First);
        for (n, var) in self.api_key_envs.iter().enumerate() {
            push(std::env::var(var).ok(), KeySource::Env(n));
        }
        for (n, key) in self.api_keys.iter().enumerate() {
            push(Some(key.clone()), KeySource::Inline(n));
        }
        for (n, named) in self.keys.iter().enumerate() {
            if named.off {
                continue;
            }
            let key = named.key.clone().or_else(|| {
                named
                    .key_env
                    .as_deref()
                    .and_then(|var| std::env::var(var).ok())
            });
            push(key, KeySource::Named(n));
        }
        out
    }

    pub(crate) fn key_list(&self) -> Vec<String> {
        self.keyed_entries()
            .into_iter()
            .map(|(key, _)| key)
            .collect()
    }

    pub(crate) fn key_infos(&self) -> Vec<KeyInfo> {
        let mut out = Vec::new();
        let mut push = |info: KeyInfo| {
            if !info.value.is_empty()
                && !out.iter().any(|known: &KeyInfo| known.value == info.value)
            {
                out.push(info);
            }
        };
        if let Some(var) = &self.api_key_env {
            push(KeyInfo::new(
                std::env::var(var).unwrap_or_default(),
                None,
                Some(var.clone()),
                false,
            ));
        } else if let Some(key) = &self.api_key {
            push(KeyInfo::new(key.clone(), None, None, false));
        }
        for var in &self.api_key_envs {
            push(KeyInfo::new(
                std::env::var(var).unwrap_or_default(),
                None,
                Some(var.clone()),
                false,
            ));
        }
        for key in &self.api_keys {
            push(KeyInfo::new(key.clone(), None, None, false));
        }
        for named in &self.keys {
            push(KeyInfo::from(named));
        }
        out
    }

    fn key(&self) -> Option<String> {
        self.key_list().into_iter().next()
    }

    pub(crate) fn ring(&self, name: &str) -> KeyRing {
        KeyRing::shared(name, self.key_infos(), self.key_pick.unwrap_or_default())
    }
}

fn key_reason(provider: &Provider) -> String {
    let off: Vec<String> = provider
        .keys
        .iter()
        .filter(|key| key.off)
        .map(|key| {
            key.name
                .clone()
                .or_else(|| key.key_env.clone().map(|var| format!("${var}")))
                .unwrap_or_else(|| "an unnamed key".to_string())
        })
        .collect();
    if !off.is_empty() && provider.key_list().is_empty() {
        return format!("key {} is switched off", off.join(", "));
    }
    match &provider.api_key_env {
        Some(var) if provider.key_list().is_empty() => format!("${var} isn't set"),
        _ => "no usable api_key, api_key_env, api_key_envs or api_keys".to_string(),
    }
}

fn no_key_yet(alias: &str, provider: &Provider) -> String {
    format!("model `{alias}` needs a key, but {}", key_reason(provider))
}

fn no_key(alias: &str, name: &str, provider: &Provider) -> String {
    let config_file = place::display(&killi_home().join("config.toml"));
    let advice = match provider.api_key_env {
        Some(_) => format!(
            "export it, or set api_key / api_keys under [providers.{name}] in {config_file}, or start with -m <provider/model>"
        ),
        None => format!("set api_key or api_keys under [providers.{name}] in {config_file}"),
    };
    format!("{}: {advice}", no_key_yet(alias, provider))
}

pub async fn sync_models(only: Option<&str>) -> Result<Vec<String>> {
    let config = Config::load()?;
    let mut out = Vec::new();
    for (name, provider) in &config.providers {
        if only.is_some_and(|want| want != name) {
            continue;
        }
        let Some(key) = provider.ring(name).current() else {
            continue;
        };
        let Some(base) = provider.base_url.as_deref() else {
            continue;
        };
        let inline = provider.api_key.is_some() && provider.api_key_env.is_none();
        let synced = if base.starts_with("https://opencode.ai/inference/go/") {
            let result = match (inline, provider.api_key_env.as_deref()) {
                (true, _) => crate::login::opencode_go_add(Some(&key)).await,
                (false, Some(env)) => crate::login::opencode_go_add_env(env, &key).await,
                (false, None) => crate::login::opencode_go_add(None).await,
            };
            result.map(|outcome| {
                out.extend(outcome.notes);
                outcome.added
            })
        } else if zai::ours(provider) {
            match (inline, provider.api_key_env.as_deref()) {
                (true, _) => zai::add(&key).await,
                (false, Some(env)) => zai::add_env(env, &key).await,
                (false, None) => continue,
            }
        } else {
            continue;
        };
        match synced {
            Ok(added) => {
                let count = Config::load()?
                    .models
                    .values()
                    .filter(|model| model.provider == added.provider)
                    .count();
                out.push(added.report());
                out.push(format!("{}: {count} models", added.provider));
            }
            Err(error) => out.push(format!("{name}: {error:#}")),
        }
    }
    if out.is_empty() {
        out.push("No OpenCode Go or Z.ai provider with a key to sync.".to_string());
    }
    Ok(out)
}

pub fn killi_home() -> PathBuf {
    place::killi_home()
}

pub(super) fn cache_path(name: &str) -> PathBuf {
    killi_home().join("cache").join(name)
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
        .or_else(system_home)
        .unwrap_or_else(|| PathBuf::from("/"))
}

pub(crate) fn system_home() -> Option<PathBuf> {
    use std::ffi::{CStr, OsStr};
    use std::os::unix::ffi::OsStrExt;
    let mut size = 1024;
    loop {
        let mut buf = vec![0u8; size];
        // SAFETY: getpwuid_r only writes into the entry and buffer passed in.
        let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
        let mut found: *mut libc::passwd = std::ptr::null_mut();
        // SAFETY: the pointers and the buffer length match the objects above.
        let code = unsafe {
            libc::getpwuid_r(
                libc::getuid(),
                &mut entry,
                buf.as_mut_ptr().cast::<libc::c_char>(),
                buf.len(),
                &mut found,
            )
        };
        if code == libc::ERANGE && size < (1 << 20) {
            size *= 2;
            continue;
        }
        if code != 0 || found.is_null() || entry.pw_dir.is_null() {
            return None;
        }
        // SAFETY: pw_dir is a NUL-terminated string inside buf, which is still alive.
        let dir = unsafe { CStr::from_ptr(entry.pw_dir) };
        return Some(PathBuf::from(OsStr::from_bytes(dir.to_bytes())));
    }
}

#[cfg(test)]
mod tests;
