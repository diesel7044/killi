use super::*;

#[derive(Debug, Clone, Deserialize)]
pub struct Model {
    pub provider: String,
    pub model: String,
    pub max_context_size: Option<u64>,
    pub max_output_size: Option<u64>,
    #[serde(default)]
    pub capabilities: ModelCapabilities,
    #[serde(default)]
    pub catalog_capabilities: ModelCapabilities,
    pub protocol: Option<String>,
    pub base_url: Option<String>,
    #[serde(default)]
    pub cache_control: bool,
    pub default_effort: Option<String>,
    #[serde(default)]
    pub support_efforts: Vec<String>,
    #[serde(default)]
    pub display_name: Option<String>,
    pub reply_tokens: Option<u64>,
    pub slots: Option<u32>,
    #[serde(default)]
    pub public_only: bool,
    pub rest_until: Option<String>,
    pub compact_at: Option<u64>,
    pub summary_tokens: Option<u64>,
    pub verbatim_tokens: Option<u64>,
    pub after_compact_tokens: Option<u64>,
}

impl Model {
    pub fn resting(&self) -> Option<RestUntil> {
        self.rest_until
            .as_deref()
            .and_then(RestUntil::parse)
            .filter(|rest| rest.is_resting())
    }

    pub fn resolved_capabilities(&self) -> Capabilities {
        self.resolved_capabilities_with(CapabilityPatch::default())
    }

    pub fn resolved_capabilities_with(&self, served: CapabilityPatch) -> Capabilities {
        let mut capabilities = self
            .catalog_capabilities
            .resolved_with(served)
            .apply(self.capabilities.patch);
        if self.support_efforts.iter().any(|effort| effort == "off") {
            capabilities.always_thinking = false;
        }
        capabilities
    }
}

#[derive(Debug, Default, Clone, Deserialize)]
pub struct ThinkingConfig {
    pub enabled: Option<bool>,
}

#[derive(Clone)]
pub struct ResolvedModel {
    pub alias: String,
    pub key_number: Option<usize>,
    pub model: String,
    pub display_name: Option<String>,
    pub protocol: Protocol,
    pub base_url: String,
    pub api_key: String,
    pub provider: String,
    pub keys: Option<KeyRing>,
    pub headers: BTreeMap<String, String>,
    pub tool_names: BTreeMap<String, String>,
    pub session_header: Option<String>,
    pub ca_file: Option<String>,
    pub max_output: Option<u64>,
    pub context_window: Option<u64>,
    pub levels: Vec<Level>,
    pub thinking_tokens: Option<u64>,
    pub reply_tokens: Option<u64>,
    pub slots: Option<u32>,
    pub public_only: bool,
    pub room: Option<Room>,
    pub capabilities: Capabilities,
    pub thinking: Thinking,
    pub cache_control: bool,
    pub plan: Option<Plan>,
}

impl ResolvedModel {
    pub fn alias_with_key(&self) -> String {
        match self.key_number {
            Some(number) => format!("{}#{number}", self.alias),
            None => self.alias.clone(),
        }
    }

    pub fn display_with_key(&self) -> String {
        let name = self.display_name.as_deref().unwrap_or(&self.alias);
        match self.key_number {
            Some(number) => format!("{name}#{number}"),
            None => name.to_string(),
        }
    }

    pub fn set_thinking(&mut self, thinking: Thinking) {
        let thinking_tokens = if !self.levels.iter().any(|l| l.thinking_tokens.is_some()) {
            None
        } else if thinking == Thinking::Off {
            Some(0)
        } else {
            thinking
                .wire_effort()
                .and_then(|id| {
                    self.levels
                        .iter()
                        .find(|level| level.id == id)
                        .and_then(|level| level.thinking_tokens)
                })
                .or_else(|| {
                    self.levels
                        .iter()
                        .find(|level| level.thinking_tokens.is_some_and(|n| n > 0))
                        .and_then(|level| level.thinking_tokens)
                })
        };
        let reply = self
            .reply_tokens
            .or(self.max_output)
            .or_else(|| self.context_window.map(room::reply_default));
        if let Some(room) = &mut self.room {
            let old_base = Room::new(
                room.window,
                self.thinking_tokens,
                reply,
                RoomSettings::default(),
            )
            .compact_at;
            let cap = (room.compact_at < old_base).then_some(room.compact_at);
            *room = Room::new(
                room.window,
                thinking_tokens,
                reply,
                RoomSettings {
                    summary_tokens: Some(room.summary_tokens),
                    verbatim_tokens: Some(room.verbatim_tokens),
                    user_tokens: Some(room.user_tokens),
                    after_compact_tokens: Some(room.after_compact_tokens),
                    compact_at: cap,
                    agent_compact_at: cap.map(CompactAt::Tokens),
                },
            );
        }
        self.thinking = thinking;
        self.thinking_tokens = thinking_tokens;
    }

    pub(crate) fn key(&self) -> String {
        self.keys
            .as_ref()
            .and_then(KeyRing::current)
            .unwrap_or_else(|| self.api_key.clone())
    }

    pub fn unconfigured() -> Self {
        Self {
            alias: String::new(),
            key_number: None,
            model: String::new(),
            display_name: None,
            protocol: Protocol::OpenAi,
            base_url: String::new(),
            api_key: String::new(),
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
            capabilities: Capabilities::default(),
            thinking: Thinking::Off,
            cache_control: false,
            plan: None,
        }
    }
}

impl std::fmt::Debug for ResolvedModel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let key = if self.api_key.is_empty() {
            "unset".to_string()
        } else {
            format!("<redacted {} chars>", self.api_key.len())
        };
        f.debug_struct("ResolvedModel")
            .field("alias", &self.alias)
            .field("key_number", &self.key_number)
            .field("model", &self.model)
            .field("display_name", &self.display_name)
            .field("protocol", &self.protocol)
            .field("base_url", &self.base_url)
            .field("api_key", &key)
            .field("provider", &self.provider)
            .field("keys", &self.keys.as_ref().map(KeyRing::summary))
            .field("headers", &self.headers)
            .field("tool_names", &self.tool_names)
            .field("session_header", &self.session_header)
            .field("ca_file", &self.ca_file)
            .field("max_output", &self.max_output)
            .field("context_window", &self.context_window)
            .field("levels", &self.levels)
            .field("thinking_tokens", &self.thinking_tokens)
            .field("reply_tokens", &self.reply_tokens)
            .field("slots", &self.slots)
            .field("public_only", &self.public_only)
            .field("room", &self.room)
            .field("capabilities", &self.capabilities)
            .field("thinking", &self.thinking)
            .field("cache_control", &self.cache_control)
            .field("plan", &self.plan)
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Plan {
    ChatGpt,
    Grok,
}

impl Plan {
    pub fn of(kind: &str) -> Option<Plan> {
        match kind {
            "chatgpt" => Some(Plan::ChatGpt),
            "grok" => Some(Plan::Grok),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Protocol {
    OpenAi,
    Anthropic,
    Responses,
    CommandCode,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Thinking {
    Off,
    On,
    Effort(String),
}
