use super::*;
use std::fs;

use anyhow::{Context, Result, bail};

pub(super) fn expand_home(path: &str) -> String {
    match path.strip_prefix("~/") {
        Some(rest) => home().join(rest).display().to_string(),
        None => path.to_string(),
    }
}

impl Config {
    pub fn load() -> Result<Self> {
        let path = killi_home().join("config.toml");
        let text = match fs::read_to_string(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => bail!(
                "no config yet at {}; run `killi init` to write one to edit, `killi import` to copy another agent's, or `killi login` to start on a subscription",
                path.display()
            ),
            read => read.with_context(|| format!("could not read {}", path.display()))?,
        };
        let mut config: Self = toml::from_str(&text)
            .with_context(|| format!("invalid config in {}", path.display()))?;
        for warning in config.rest_warnings() {
            eprintln!("killi: {warning}");
        }
        if let Ok(settings) = fs::read_to_string(killi_home().join("settings.json")) {
            config.hooks.add_settings(&settings);
        }
        Ok(config)
    }

    pub fn resting(&self, alias: &str) -> Option<RestUntil> {
        let (base, _) = super::split_key_suffix(alias);
        self.models.get(base).and_then(Model::resting)
    }

    pub fn rest_warnings(&self) -> Vec<String> {
        self.models
            .iter()
            .filter_map(|(alias, model)| {
                let text = model.rest_until.as_deref()?;
                RestUntil::parse(text).is_none().then(|| {
                    format!(
                        "[models.\"{alias}\"] rest_until = {text:?} can't be read; use a date like 2027-01-07 or a time like 2027-01-07T09:00:00Z. It is ignored."
                    )
                })
            })
            .collect()
    }

    pub fn resolve(&self, requested: Option<&str>) -> Result<ResolvedModel> {
        self.resolve_with(requested, true)
    }

    pub fn resolve_without_key(&self, requested: Option<&str>) -> Result<ResolvedModel> {
        self.resolve_with(requested, false)
    }

    pub fn resolve_for(&self, requested: Option<&str>, surface: Surface) -> Result<ResolvedModel> {
        let model = self.resolve(requested)?;
        model.capabilities.validate(&model.alias, surface)?;
        Ok(model)
    }

    pub fn model_supports(&self, alias: &str, surface: Surface) -> bool {
        self.resolve_without_key(Some(alias))
            .is_ok_and(|model| model.capabilities.supports(surface))
    }

    fn resolve_with(&self, requested: Option<&str>, key_required: bool) -> Result<ResolvedModel> {
        let Some(alias) = requested.or(self.default_model.as_deref()) else {
            bail!(
                "no model chosen: pass -m <provider/model> or set default_model in {}",
                place::display(&killi_home().join("config.toml"))
            );
        };
        let (base, key_number) = super::split_key_suffix(alias);
        let Some(model) = self.models.get(base) else {
            bail!(
                "unknown model `{alias}`; models are listed under [models.\"...\"] in {}",
                place::display(&killi_home().join("config.toml"))
            );
        };
        let Some(provider) = self.providers.get(&model.provider) else {
            bail!(
                "model `{alias}` names provider `{}`, which isn't configured",
                model.provider
            );
        };
        let plan = Plan::of(&provider.kind);
        let protocol = match model.protocol.as_deref().unwrap_or(&provider.kind) {
            "openai" => Protocol::OpenAi,
            "anthropic" => Protocol::Anthropic,
            "openai_responses" | "chatgpt" | "grok" => Protocol::Responses,
            "commandcode" => Protocol::CommandCode,
            other => bail!(
                "model `{alias}` uses the `{other}` API, which killi doesn't support; use openai, anthropic, openai_responses, commandcode, chatgpt or grok"
            ),
        };
        if plan.is_some() && protocol != Protocol::Responses {
            bail!(
                "model `{alias}` runs on a `{}` plan, which takes only the Responses API; remove its `protocol`",
                provider.kind
            );
        }
        let base_url = match (
            model.base_url.as_ref().or(provider.base_url.as_ref()),
            protocol,
        ) {
            (_, _) if plan == Some(Plan::Grok) => super::GROK_BASE_URL.to_string(),
            (Some(url), _) => url.clone(),
            (None, Protocol::Anthropic) => "https://api.anthropic.com".to_string(),
            (None, Protocol::CommandCode) => "https://api.commandcode.ai".to_string(),
            (None, _) => "https://api.openai.com/v1".to_string(),
        };
        let ring = if plan.is_some() {
            KeyRing::empty(&model.provider)
        } else {
            provider.ring(&model.provider)
        };
        if let Some(number) = key_number {
            let len = ring.len();
            if number == 0 || number > len {
                bail!(
                    "provider {} has only {len} key(s); `{alias}` names key {number}",
                    model.provider
                );
            }
        }
        let ring = match key_number {
            Some(number) => ring.pinned(number - 1),
            None => ring,
        };
        let api_key = match plan.is_some() {
            true => String::new(),
            false if key_required => ring
                .current()
                .ok_or_else(|| anyhow::anyhow!("{}", no_key(alias, &model.provider, provider)))?,
            false => ring.current().unwrap_or_default(),
        };
        let base_url = base_url.trim_end_matches('/').to_string();
        let served = super::served::lookup(&base_url, &model.model);
        let served_patch = CapabilityPatch {
            image_in: served.as_ref().and_then(|s| s.images),
            ..CapabilityPatch::default()
        };
        let capabilities = model.resolved_capabilities_with(served_patch);
        let levels = self.levels(alias);
        let thinking = self.thinking_for(alias, model, served.as_ref());
        let reply_tokens = model
            .reply_tokens
            .or_else(|| served.as_ref().and_then(|s| s.reply_tokens));
        let max_output = model
            .max_output_size
            .or_else(|| served.as_ref().and_then(|s| s.max_completion_tokens));
        let context_window = model
            .max_context_size
            .or_else(|| served.as_ref().and_then(|s| s.context_window))
            .or_else(|| {
                super::learned::lookup_window(
                    base,
                    key_number.or_else(|| (!ring.is_empty()).then(|| ring.current_number())),
                )
            })
            .or_else(|| super::catalog::lookup(&model.model));
        let thinking_tokens = thinking_tokens_for(&thinking, &levels);
        let room = context_window.map(|window| {
            Room::new(
                window,
                thinking_tokens,
                reply_tokens
                    .or(max_output)
                    .or_else(|| context_window.map(room::reply_default)),
                RoomSettings {
                    compact_at: model.compact_at,
                    summary_tokens: model.summary_tokens,
                    verbatim_tokens: model.verbatim_tokens,
                    user_tokens: self.compaction.user_tokens,
                    after_compact_tokens: model.after_compact_tokens,
                    agent_compact_at: self.agent.compact_at,
                },
            )
        });
        Ok(ResolvedModel {
            alias: base.to_string(),
            key_number,
            model: model.model.clone(),
            display_name: model.display_name.clone(),
            protocol,
            base_url,
            api_key,
            provider: model.provider.clone(),
            keys: Some(ring),
            headers: provider.custom_headers.clone(),
            tool_names: provider.tool_names.clone(),
            session_header: provider.session_header.clone(),
            ca_file: provider.ca_file.as_deref().map(expand_home),
            max_output,
            context_window,
            levels,
            thinking_tokens,
            reply_tokens,
            slots: model
                .slots
                .or_else(|| served.as_ref().and_then(|s| s.slots)),
            public_only: model.public_only,
            room,
            capabilities,
            thinking,
            cache_control: model.cache_control,
            plan,
        })
    }

    pub fn first_keyed(&self) -> Option<&str> {
        self.models
            .iter()
            .find(|(alias, model)| {
                self.model_allowed(alias)
                    && model
                        .resolved_capabilities()
                        .supports(crate::config::Surface::Root)
                    && self.providers.get(&model.provider).is_some_and(|provider| {
                        Plan::of(&provider.kind).is_none() && provider.key().is_some()
                    })
            })
            .map(|(alias, _)| alias.as_str())
    }

    pub fn model_allowed(&self, alias: &str) -> bool {
        let (base, _) = super::split_key_suffix(alias);
        let provider = base.split_once('/').map_or(base, |(provider, _)| provider);
        self.models_filter
            .get(provider)
            .is_none_or(|filter| filter.allows(base))
    }

    pub fn missing_key(&self, requested: Option<&str>) -> bool {
        let Some(alias) = requested.or(self.default_model.as_deref()) else {
            return false;
        };
        let (base, _) = super::split_key_suffix(alias);
        let Some(model) = self.models.get(base) else {
            return false;
        };
        let Some(provider) = self.providers.get(&model.provider) else {
            return false;
        };
        Plan::of(&provider.kind).is_none() && provider.key().is_none()
    }

    pub fn find_provider(&self, ours: fn(&Provider) -> bool) -> Option<(&str, bool)> {
        self.providers
            .iter()
            .find(|(_, provider)| ours(provider))
            .map(|(name, provider)| (name.as_str(), provider.key().is_some()))
    }

    pub fn commandcode_model<'a>(&'a self, requested: Option<&'a str>) -> Option<&'a str> {
        let alias = requested.or(self.default_model.as_deref())?;
        let (base, _) = super::split_key_suffix(alias);
        let model = self.models.get(base)?;
        (self.providers.get(&model.provider)?.kind == "commandcode").then_some(alias)
    }

    pub fn chatgpt_model<'a>(&'a self, requested: Option<&'a str>) -> Option<&'a str> {
        let alias = requested.or(self.default_model.as_deref())?;
        let (base, _) = super::split_key_suffix(alias);
        let model = self.models.get(base)?;
        (self.providers.get(&model.provider)?.kind == "chatgpt").then_some(alias)
    }

    fn thinking_for(
        &self,
        alias: &str,
        model: &Model,
        served: Option<&super::served::Served>,
    ) -> Thinking {
        let capabilities = model.resolved_capabilities();
        if self.thinking.enabled == Some(false) && !capabilities.always_thinking {
            return Thinking::Off;
        }
        if !capabilities.thinking {
            return Thinking::Off;
        }
        let effort = model
            .default_effort
            .clone()
            .or_else(|| served.and_then(|s| s.default_reasoning_level.clone()))
            .or_else(|| {
                let efforts = self.efforts(alias);
                let real: Vec<&String> = efforts
                    .iter()
                    .filter(|e| e.as_str() != "off" && e.as_str() != "on")
                    .collect();
                (!real.is_empty()).then(|| real[real.len() / 2].clone())
            });
        let thinking = effort
            .as_deref()
            .map_or(Thinking::On, |pick| self.thinking_for_effort(alias, pick));
        match (thinking, capabilities.always_thinking) {
            (Thinking::Off, true) => match model.support_efforts.len() {
                0 => Thinking::On,
                len => Thinking::parse(&model.support_efforts[len / 2]),
            },
            (thinking, _) => thinking,
        }
    }

    pub fn thinking_for_effort(&self, _alias: &str, pick: &str) -> Thinking {
        let (name, _) = split_effort_pick(pick);
        Thinking::parse(name)
    }

    #[cfg(test)]
    pub fn highest_real_effort(&self, alias: &str) -> String {
        let real: Vec<String> = self
            .efforts(alias)
            .into_iter()
            .filter(|effort| !matches!(effort.as_str(), "off" | "on"))
            .collect();
        real.iter()
            .filter(|effort| effort_rank(effort) != usize::MAX)
            .max_by_key(|effort| effort_rank(effort))
            .or_else(|| real.last())
            .cloned()
            .unwrap_or_else(|| "on".to_string())
    }

    pub fn guidance(&self) -> &str {
        self.prompt
            .system
            .as_deref()
            .filter(|text| !text.trim().is_empty())
            .unwrap_or(crate::prompt::DEFAULT)
    }

    pub fn display_name<'a>(&'a self, alias: &'a str) -> &'a str {
        let (base, _) = super::split_key_suffix(alias);
        self.models
            .get(base)
            .and_then(|m| m.display_name.as_deref())
            .unwrap_or(alias)
    }

    pub fn levels(&self, alias: &str) -> Vec<Level> {
        let (base, _) = super::split_key_suffix(alias);
        let served = self
            .models
            .get(base)
            .and_then(|model| self.served_for(model));
        let ids = self.effort_ids(alias, served.as_ref());
        let known = served
            .as_ref()
            .filter(|s| !s.levels.is_empty())
            .map(|s| &s.levels);
        ids.into_iter()
            .map(|id| {
                known
                    .and_then(|levels| {
                        levels.iter().find(|level| {
                            super::levels::level_id(&level.id) == super::levels::level_id(&id)
                        })
                    })
                    .cloned()
                    .unwrap_or_else(|| Level {
                        label: if id == "off" {
                            "no thinking, answers at once".to_string()
                        } else if id == "on" {
                            "the provider's default effort".to_string()
                        } else {
                            String::new()
                        },
                        id,
                        thinking_tokens: None,
                    })
            })
            .collect()
    }

    pub fn efforts(&self, alias: &str) -> Vec<String> {
        self.levels(alias)
            .into_iter()
            .map(|level| level.id)
            .collect()
    }

    fn effort_ids(&self, alias: &str, served: Option<&super::served::Served>) -> Vec<String> {
        let (base, _) = super::split_key_suffix(alias);
        let Some(model) = self.models.get(base) else {
            return vec![
                "off".into(),
                "on".into(),
                "low".into(),
                "medium".into(),
                "high".into(),
            ];
        };
        let capabilities = model.resolved_capabilities();
        if !capabilities.thinking {
            return vec!["off".into()];
        }
        let declared = model.support_efforts.clone();
        let served_levels = served
            .map(|s| &s.levels)
            .filter(|levels| !levels.is_empty());
        let levels = if let Some(levels) = served_levels {
            order_efforts(levels.iter().map(|level| level.id.clone()).collect())
        } else if declared.is_empty() {
            let served = served.map(|s| s.efforts.clone()).unwrap_or_default();
            if served.is_empty() {
                vec!["on".into(), "low".into(), "medium".into(), "high".into()]
            } else {
                order_efforts(served)
            }
        } else {
            declared.clone()
        };
        let mut out = Vec::new();
        if !capabilities.always_thinking {
            out.push("off".to_string());
        }
        for level in levels {
            let level = super::levels::level_id(&level).to_string();
            if !out.contains(&level) {
                out.push(level);
            }
        }
        for level in declared {
            let level = super::levels::level_id(&level).to_string();
            if !out.contains(&level) {
                out.push(level);
            }
        }
        out
    }

    fn served_for(&self, model: &Model) -> Option<super::served::Served> {
        let url = model
            .base_url
            .as_deref()
            .or_else(|| self.providers.get(&model.provider)?.base_url.as_deref())?;
        super::served::lookup(url, &model.model)
    }
}

fn effort_rank(effort: &str) -> usize {
    [
        "off", "none", "minimal", "low", "medium", "high", "xhigh", "max",
    ]
    .iter()
    .position(|name| *name == effort)
    .unwrap_or(usize::MAX)
}

fn order_efforts(levels: Vec<String>) -> Vec<String> {
    let mut ranked: Vec<(usize, usize, String)> = levels
        .into_iter()
        .enumerate()
        .map(|(at, level)| (effort_rank(&level), at, level))
        .collect();
    ranked.sort_by_key(|(rank, at, _)| (*rank, *at));
    let mut out = Vec::new();
    for (_, _, level) in ranked {
        if !out.contains(&level) {
            out.push(level);
        }
    }
    out
}

pub(crate) fn split_effort_pick(pick: &str) -> (&str, Option<u32>) {
    let (name, _) = pick.split_once(char::is_whitespace).unwrap_or((pick, ""));
    (name, None)
}

fn thinking_tokens_for(thinking: &Thinking, levels: &[Level]) -> Option<u64> {
    if !levels.iter().any(|level| level.thinking_tokens.is_some()) {
        return None;
    }
    if *thinking == Thinking::Off {
        return Some(0);
    }
    thinking
        .wire_effort()
        .and_then(|id| levels.iter().find(|level| level.id == id))
        .and_then(|level| level.thinking_tokens)
        .or_else(|| {
            levels
                .iter()
                .find(|level| level.thinking_tokens.is_some_and(|n| n > 0))
                .and_then(|level| level.thinking_tokens)
        })
}

impl Thinking {
    pub fn parse(effort: &str) -> Self {
        match super::levels::level_id(effort) {
            "on" => Thinking::On,
            "off" => Thinking::Off,
            other => Thinking::Effort(other.to_string()),
        }
    }

    pub fn wire_effort(&self) -> Option<&str> {
        match self {
            Thinking::Effort(effort) => Some(effort.as_str()),
            Thinking::On | Thinking::Off => None,
        }
    }

    pub fn label(&self) -> &str {
        match self {
            Thinking::Off => "off",
            Thinking::On => "on",
            Thinking::Effort(effort) => effort,
        }
    }
}
