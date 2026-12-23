mod anthropic;
mod capability;
mod commandcode;
mod error;
mod history;
mod openai;
pub(crate) mod pacer;
mod responses;
mod tokens;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use futures_util::StreamExt;
use reqwest::StatusCode;
use serde_json::{Value, json};

#[cfg(test)]
use crate::config::KeyPick;
use crate::config::{KeyFailure, KeyRing, Plan, Protocol, ResolvedModel, Surface};

use error::{
    LONGEST_WAIT, backoff, body_excerpt, body_text, classify, classify_stream_error,
    classify_stream_status, excerpt, transport_failure,
};
use history::{
    MAX_STREAMED_CALLS, arguments_object, arguments_valid, content_text, image_url, inverted_names,
    json_arguments, omitted_image, session_name, system_text, wire_id, wire_id_value, wire_name,
};
use pacer::Pacer;
use tokens::cap_output;

pub(crate) use anthropic::drops_signed_thinking;
pub use capability::RequestCapabilities;
pub(crate) use capability::has_new_image;
pub(crate) use commandcode::CLI_VERSION;
pub(crate) use error::error_chain;
pub use error::{ErrorKind, ProviderError};
pub use openai::REASONING_KEYS;
pub(crate) use tokens::{IMAGE_OMITTED, IMAGE_TOKEN_RESERVE};

#[cfg(test)]
use tokens::{OUTPUT_SAFETY_TOKENS, estimated_input_tokens};

const MAX_ATTEMPTS: u32 = 10;
const TRANSPORT_ATTEMPTS: u32 = 3;

#[derive(Clone, Copy)]
struct Attempts {
    max: u32,
    transport: u32,
}

impl Attempts {
    fn configured() -> Self {
        let limits = crate::limits::get();
        Self {
            max: crate::limits::pick(limits.llm_attempts, MAX_ATTEMPTS),
            transport: crate::limits::pick(limits.llm_transport_attempts, TRANSPORT_ATTEMPTS),
        }
    }

    fn hard(&self) -> u32 {
        self.max.saturating_mul(2)
    }

    #[cfg(test)]
    const UPSTREAM: Self = Self {
        max: MAX_ATTEMPTS,
        transport: TRANSPORT_ATTEMPTS,
    };
}

const EXCERPT_BYTES: usize = 8_192;

pub const USER_AGENT: &str = concat!("killi/", env!("CARGO_PKG_VERSION"));

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    pub model: ResolvedModel,

    cooldown: Rc<Cell<Option<Instant>>>,

    pace: Rc<Pacer>,

    answered: Rc<Cell<bool>>,

    dropped: Rc<RefCell<HashSet<String>>>,

    surface: Surface,
    wait_budget: Duration,
    attempts: Attempts,
    stream_id: Rc<RefCell<Option<String>>>,
    streaming: Rc<Cell<bool>>,
}

#[derive(Debug, Default, Clone)]
pub struct Usage {
    pub prompt: u64,
    pub cached: u64,

    pub cache_reported: bool,
    pub completion: u64,
    pub reasoning: u64,
}

#[derive(Debug, Default)]
pub struct Reply {
    pub text: String,
    pub reasoning: String,

    pub reasoning_key: Option<&'static str>,

    pub reasoning_items: Vec<Value>,
    pub tool_calls: Vec<ToolCall>,

    pub finish_reason: Option<String>,
    pub usage: Usage,

    pub unread_fields: Vec<String>,
}

impl Reply {
    pub fn reasoning_kept(&self) -> bool {
        !self.reasoning.is_empty() || !self.reasoning_items.is_empty()
    }

    pub fn note_unread(&mut self, key: &str) {
        let name = key.chars().take(40).collect::<String>();
        if !self.unread_fields.contains(&name) {
            self.unread_fields.push(name);
            self.unread_fields.sort();
            self.unread_fields.dedup();
            self.unread_fields.truncate(8);
        }
    }

    pub fn repair_call_arguments(&mut self) {
        for call in &mut self.tool_calls {
            if call.arguments.trim().is_empty() {
                call.arguments = "{}".into();
            }
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct ToolCall {
    pub id: String,
    pub name: String,

    pub arguments: String,

    pub extra_content: Option<Value>,
}

pub enum Delta<'a> {
    Text(&'a str),
    Reasoning(&'a str),

    Tool(&'a str),
    Notice(String),
    Retry {
        attempt: u32,
        wait: Duration,
        reason: &'a str,
    },
}

#[derive(Default)]
pub(crate) struct SseLines {
    buffer: Vec<u8>,
    scan: usize,
}

impl SseLines {
    pub(crate) fn push(&mut self, chunk: &[u8]) {
        self.buffer.extend_from_slice(chunk);
    }

    pub(crate) fn next_line(&mut self) -> Option<Vec<u8>> {
        let Some(rel) = self.buffer[self.scan..].iter().position(|&b| b == b'\n') else {
            self.scan = self.buffer.len();
            return None;
        };
        let end = self.scan + rel;
        let line: Vec<u8> = self.buffer.drain(..=end).collect();
        self.scan = 0;
        Some(line)
    }

    pub(crate) fn rest(&mut self) -> &[u8] {
        self.scan = self.buffer.len();
        &self.buffer
    }
}

struct Prepared {
    url: String,
    body: Vec<u8>,
    headers: Vec<(String, String)>,
}

trait StreamParser {
    fn event(
        &mut self,
        event: &Value,
        reply: &mut Reply,
        on_delta: &mut dyn FnMut(Delta),
    ) -> Result<(), Failure>;
    fn done(&mut self) {}
    fn finish(&mut self, reply: &mut Reply) -> Result<(), Failure>;
}

#[derive(Debug, Default)]
struct Failure {
    kind: ErrorKind,
    needs: Option<u64>,
    fits: Option<u64>,
    status: Option<u16>,
    retryable: bool,
    retry_after: Option<Duration>,
    server_wait: Option<Duration>,
    max_attempts: Option<u32>,

    pre_stream: bool,
    message: String,
}

impl Failure {
    fn of(kind: ErrorKind, status: Option<u16>, retryable: bool, message: String) -> Self {
        Self {
            kind,
            needs: None,
            fits: None,
            status,
            retryable,
            retry_after: None,
            server_wait: None,
            max_attempts: None,
            pre_stream: false,
            message,
        }
    }
    fn fatal(message: String) -> Self {
        Self::of(ErrorKind::Other, None, false, message)
    }
    fn transient(message: String) -> Self {
        Self::of(ErrorKind::Other, None, true, message)
    }
    fn refused(message: String) -> Self {
        Self::of(ErrorKind::Refused, None, false, message)
    }
}

impl From<crate::login::TokenError> for Failure {
    fn from(error: crate::login::TokenError) -> Self {
        match error {
            crate::login::TokenError::SignIn(message) => {
                Failure::of(ErrorKind::Auth, None, false, message)
            }
            crate::login::TokenError::Transient(message) => Failure::transient(message),
        }
    }
}

impl Client {
    pub fn new(model: ResolvedModel) -> Result<Self> {
        Self::for_surface(model, Surface::Root)
    }

    pub fn for_surface(model: ResolvedModel, surface: Surface) -> Result<Self> {
        model.capabilities.validate(&model.alias, surface)?;
        model
            .capabilities
            .validate_thinking(&model.alias, &model.thinking)?;
        let limits = crate::limits::get();
        let mut builder = reqwest::Client::builder().user_agent(USER_AGENT);
        if let Some(connect) = crate::limits::secs_opt(limits.llm_connect_timeout) {
            builder = builder.connect_timeout(connect);
        }
        if let Some(read) = crate::limits::secs_opt(limits.llm_read_timeout) {
            builder = builder.read_timeout(read);
        }
        if let Some(ca_file) = &model.ca_file {
            let pem = std::fs::read(ca_file)
                .with_context(|| format!("could not read ca_file {ca_file}"))?;
            builder = builder.add_root_certificate(
                reqwest::Certificate::from_pem(&pem)
                    .with_context(|| format!("ca_file {ca_file} is not a PEM certificate"))?,
            );
        }
        let http = builder.build()?;
        let mut model = model;
        model.keys = Some(
            model
                .keys
                .clone()
                .unwrap_or_else(|| KeyRing::single(&model.provider, &model.api_key)),
        );
        Ok(Self {
            http,
            model,
            cooldown: Rc::new(Cell::new(None)),
            pace: Rc::new(Pacer::new()),
            answered: Rc::new(Cell::new(false)),
            dropped: Rc::new(RefCell::new(HashSet::new())),
            surface,
            wait_budget: crate::limits::secs(limits.llm_max_wait),
            attempts: Attempts::configured(),
            stream_id: Rc::new(RefCell::new(None)),
            streaming: Rc::new(Cell::new(false)),
        })
    }

    #[cfg(test)]
    pub(crate) fn upstream(model: ResolvedModel) -> Result<Self> {
        let mut client = Self::new(model)?;
        client.attempts = Attempts::UPSTREAM;
        Ok(client)
    }

    pub fn can_end_thinking(&self) -> bool {
        self.model
            .levels
            .iter()
            .any(|level| level.thinking_tokens.is_some())
    }

    pub async fn end_thinking(&self) -> bool {
        if !self.streaming.get() || !self.can_end_thinking() {
            return false;
        }
        let Some(id) = self.stream_id.borrow().clone() else {
            return false;
        };
        let url = format!(
            "{}/chat/completions/control",
            self.model.base_url.trim_end_matches('/')
        );
        let body =
            serde_json::to_vec(&json!({ "id": id, "action": "reasoning_end" })).unwrap_or_default();
        let mut request = self
            .http
            .post(&url)
            .header("authorization", format!("Bearer {}", self.model.key()))
            .header("content-type", "application/json")
            .body(body);
        for (name, value) in &self.model.headers {
            request = request.header(name.as_str(), value.as_str());
        }
        request
            .send()
            .await
            .is_ok_and(|response| response.status().is_success())
    }

    fn learn_from_failure(&self, failure: &Failure) {
        if failure.kind != ErrorKind::Overflow {
            return;
        }
        let Some(fit) = crate::config::learned::parse_fit(&failure.message) else {
            return;
        };
        let Some(fits) = fit.fits else {
            return;
        };
        let key = self
            .model
            .key_number
            .or_else(|| (!self.keys().is_empty()).then(|| self.keys().current_number()));
        crate::config::learned::remember_key(&self.model.alias, key, fits, fit.memory_fit);
    }

    fn keys(&self) -> &KeyRing {
        self.model
            .keys
            .as_ref()
            .expect("Client::new always gives the model a key ring")
    }

    pub fn with_surface(mut self, surface: Surface) -> Self {
        self.surface = surface;
        self
    }

    #[cfg(test)]
    fn prepare(&self, messages: &[Value], tools: &[Value], cache_key: &str) -> Result<Prepared> {
        self.prepare_with(
            messages,
            tools,
            cache_key,
            RequestCapabilities::default(),
            false,
        )
    }

    fn prepare_with(
        &self,
        messages: &[Value],
        tools: &[Value],
        cache_key: &str,
        requested: RequestCapabilities,
        text_only: bool,
    ) -> Result<Prepared> {
        capability::validate(&self.model, self.surface, messages, tools, requested)?;
        let mut prepared = match self.model.protocol {
            Protocol::OpenAi => openai::prepare(&self.model, messages, tools, cache_key),
            Protocol::Anthropic => {
                anthropic::prepare(&self.model, messages, tools, &self.dropped.borrow())
            }
            Protocol::Responses => responses::prepare(&self.model, messages, tools, cache_key),
            Protocol::CommandCode => commandcode::prepare(&self.model, messages, tools, cache_key),
        }?;
        if text_only && !tools.is_empty() {
            let mut body: Value = serde_json::from_slice(&prepared.body)?;
            let choice = match self.model.protocol {
                Protocol::Anthropic => Some(json!({"type": "none"})),
                Protocol::CommandCode => None,
                Protocol::OpenAi | Protocol::Responses => Some(json!("none")),
            };
            if let Some(choice) = choice {
                body["tool_choice"] = choice;
                prepared.body = serde_json::to_vec(&body)?;
            }
        }
        if let Some(name) = &self.model.session_header {
            prepared.headers.push((name.clone(), cache_key.to_string()));
        }
        Ok(prepared)
    }

    pub async fn complete(
        &self,
        messages: &[Value],
        tools: &[Value],
        cache_key: &str,
        on_delta: &mut dyn FnMut(Delta),
    ) -> Result<Reply> {
        self.complete_with(messages, tools, cache_key, on_delta, false)
            .await
    }

    pub async fn complete_text(
        &self,
        messages: &[Value],
        tools: &[Value],
        cache_key: &str,
        on_delta: &mut dyn FnMut(Delta),
    ) -> Result<Reply> {
        self.complete_with(messages, tools, cache_key, on_delta, true)
            .await
    }

    async fn complete_with(
        &self,
        messages: &[Value],
        tools: &[Value],
        cache_key: &str,
        on_delta: &mut dyn FnMut(Delta),
        text_only: bool,
    ) -> Result<Reply> {
        if self.model.alias.is_empty() {
            bail!("no model is configured yet; type /provider to add one, then /model picks it");
        }
        if self.model.plan.is_none() && self.model.key().is_empty() {
            bail!(
                "model `{}` has no API key yet; type /provider to add one, or run `killi login` for a subscription",
                self.model.alias
            );
        }
        if self.model.plan.is_none() {
            self.keys().rotate_if_needed();
        }
        let mut prepared = self.prepare_with(
            messages,
            tools,
            cache_key,
            RequestCapabilities::default(),
            text_only,
        )?;
        let mut sent_key = self.keys().current_index();
        let mut switches = 0;
        let mut attempt = 1;
        let mut renewed = false;
        let mut retried_signature = false;
        let mut retried_projection = false;
        let mut burns = 0;
        let mut mine = None;
        let mut waited = Duration::ZERO;
        loop {
            let (slept, waited_peer) = self
                .wait_cooldown(
                    mine,
                    attempt,
                    self.wait_budget.saturating_sub(waited),
                    on_delta,
                )
                .await;
            waited = waited.saturating_add(slept);
            let pace = self.pace.turn();
            if !pace.is_zero() {
                on_delta(Delta::Retry {
                    attempt,
                    wait: pace,
                    reason: "pacing the provider's rate limit",
                });
                tokio::time::sleep(pace).await;
            }
            let mut failure = match self.attempt(&prepared, &mut renewed, on_delta).await {
                Ok(reply) => {
                    self.pace.relax();
                    return Ok(reply);
                }
                Err(failure) => failure,
            };
            if !retried_signature
                && attempt < self.attempts.hard()
                && self.model.protocol == Protocol::Anthropic
                && failure.status == Some(400)
                && failure
                    .message
                    .contains("Invalid `signature` in `thinking` block")
                && let Some(signature) =
                    anthropic::omit_rejected_thinking(&mut prepared.body, &failure.message)
            {
                if !signature.is_empty() {
                    self.dropped.borrow_mut().insert(signature);
                }
                retried_signature = true;
                on_delta(Delta::Retry {
                    attempt,
                    wait: Duration::ZERO,
                    reason: &failure.message,
                });
                attempt += 1;
                continue;
            }
            if !retried_projection
                && attempt < self.attempts.hard()
                && failure.pre_stream
                && failure.kind == ErrorKind::Invalid
                && matches!(failure.status, Some(400 | 422))
                && let Ok(projected) = self.prepare_with(
                    &strict_projection(messages),
                    tools,
                    cache_key,
                    RequestCapabilities::default(),
                    text_only,
                )
            {
                retried_projection = true;
                prepared = projected;
                sent_key = self.keys().current_index();
                on_delta(Delta::Retry {
                    attempt,
                    wait: Duration::ZERO,
                    reason: &failure.message,
                });
                attempt += 1;
                continue;
            }
            if self.switch_key(
                &failure,
                attempt,
                &mut switches,
                &mut sent_key,
                messages,
                tools,
                cache_key,
                text_only,
                &mut prepared,
                on_delta,
            ) {
                continue;
            }
            if matches!(failure.kind, ErrorKind::RateLimited | ErrorKind::Quota)
                && self
                    .keys()
                    .shortest_rest()
                    .is_some_and(|rest| rest >= Duration::from_secs(120))
            {
                on_delta(Delta::Notice(format!(
                    "{}: all keys are resting for a while; switching to the spare model.",
                    self.model.provider
                )));
                failure.max_attempts = Some(attempt);
            }
            if self.answered.get() && failure.kind == ErrorKind::Transport {
                failure.max_attempts = None;
            }

            if !waited_peer {
                burns += 1;
            }
            let cap = failure.max_attempts.unwrap_or(self.attempts.max);
            let spent = if failure.max_attempts.is_some() {
                attempt
            } else {
                burns
            };
            if !failure.retryable
                || spent >= cap
                || attempt >= self.attempts.hard()
                || waited >= self.wait_budget
            {
                if failure.retryable && shares_cooldown(&failure) {
                    let wait = failure.retry_after.unwrap_or_else(|| backoff(attempt));
                    self.cooldown
                        .set(Some(Instant::now() + wait.min(LONGEST_WAIT)));
                    self.pace.bump();
                }
                let advice = if self.model.plan == Some(Plan::ChatGpt) {
                    crate::login::chatgpt::advice(&failure.message)
                } else if self.model.plan == Some(Plan::Grok) {
                    crate::login::grok::advice(&failure.message)
                } else if self.model.protocol == Protocol::CommandCode
                    && failure.kind == ErrorKind::Auth
                {
                    "run `killi login command-code` to sign in again".to_string()
                } else {
                    String::new()
                };
                self.learn_from_failure(&failure);
                return Err(anyhow::Error::new(ProviderError {
                    status: failure.status,
                    wait: failure.server_wait,
                    kind: failure.kind,
                    needs: failure.needs,
                    fits: failure.fits,
                    message: failure.message,
                    attempts: attempt,
                    advice,
                }));
            }
            let wait = failure.retry_after.unwrap_or_else(|| backoff(attempt));
            on_delta(Delta::Retry {
                attempt,
                wait,
                reason: &failure.message,
            });
            if shares_cooldown(&failure) {
                let deadline = Instant::now() + wait;
                self.cooldown.set(Some(deadline));
                mine = Some(deadline);
                self.pace.bump();
            } else {
                tokio::time::sleep(wait).await;
            }
            attempt += 1;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn switch_key(
        &self,
        failure: &Failure,
        _attempt: u32,
        switches: &mut usize,
        sent_key: &mut usize,
        messages: &[Value],
        tools: &[Value],
        cache_key: &str,
        text_only: bool,
        prepared: &mut Prepared,
        on_delta: &mut dyn FnMut(Delta),
    ) -> bool {
        if self.model.plan.is_some() || *switches >= self.keys().len() {
            return false;
        }
        let kind = match failure.kind {
            ErrorKind::RateLimited => KeyFailure::RateLimited,
            ErrorKind::Quota => KeyFailure::Quota,
            ErrorKind::Auth if is_model_forbidden(failure) => return false,
            ErrorKind::Auth => KeyFailure::Auth,
            _ => return false,
        };
        let wait = match kind {
            KeyFailure::RateLimited => failure.retry_after.filter(|wait| !wait.is_zero()),
            KeyFailure::Quota if failure.status == Some(402) => Some(Duration::from_secs(3600)),
            KeyFailure::Quota => failure.server_wait,
            KeyFailure::Auth => None,
        };

        let Some(notice) = self.keys().failed(*sent_key, kind, wait) else {
            return false;
        };
        let Ok(next) = self.prepare_with(
            messages,
            tools,
            cache_key,
            RequestCapabilities::default(),
            text_only,
        ) else {
            return false;
        };
        *prepared = next;
        *sent_key = self.keys().current_index();
        *switches += 1;
        on_delta(Delta::Notice(notice));
        true
    }

    async fn wait_cooldown(
        &self,
        mine: Option<Instant>,
        attempt: u32,
        budget: Duration,
        on_delta: &mut dyn FnMut(Delta),
    ) -> (Duration, bool) {
        let Some(shared) = self.cooldown.get() else {
            return (Duration::ZERO, false);
        };
        let deadline = mine.filter(|mine| *mine > shared).unwrap_or(shared);
        let now = Instant::now();
        if deadline <= now {
            return (Duration::ZERO, false);
        }
        let wait = (deadline - now).min(budget);
        let shared = mine.is_none_or(|mine| deadline > mine);
        if shared && !wait.is_zero() {
            on_delta(Delta::Retry {
                attempt,
                wait,
                reason: "waiting out the provider's rate limit",
            });
        }
        tokio::time::sleep(wait).await;
        (wait, shared)
    }

    async fn attempt(
        &self,
        prepared: &Prepared,
        renewed: &mut bool,
        on_delta: &mut dyn FnMut(Delta),
    ) -> Result<Reply, Failure> {
        *self.stream_id.borrow_mut() = None;
        self.streaming.set(true);
        let result = self.attempt_inner(prepared, renewed, on_delta).await;
        self.streaming.set(false);
        result
    }

    async fn attempt_inner(
        &self,
        prepared: &Prepared,
        renewed: &mut bool,
        on_delta: &mut dyn FnMut(Delta),
    ) -> Result<Reply, Failure> {
        let mut request = self.http.post(&prepared.url).body(prepared.body.clone());
        let token = match self.model.plan {
            Some(plan) => Some(plan_token(&self.http, plan, &self.model.provider, None).await?),
            None => None,
        };
        if let Some(token) = &token {
            request = request.header("authorization", format!("Bearer {token}"));
        }
        for (name, value) in &prepared.headers {
            request = request.header(name.as_str(), value.as_str());
        }
        for (name, value) in &self.model.headers {
            request = request.header(name.as_str(), value.as_str());
        }
        let mut response = request
            .send()
            .await
            .map_err(|error| transport_failure(error, self.attempts.transport))?;
        self.answered.set(true);
        let status = response.status();
        if !status.is_success() {
            let retry_after = retry_after(response.headers());
            let text = body_excerpt(&mut response).await;
            if let Some(token) = token
                .as_deref()
                .filter(|_| status == StatusCode::UNAUTHORIZED && !*renewed)
            {
                let plan = self.model.plan.expect("a token means a plan");
                plan_token(&self.http, plan, &self.model.provider, Some(token)).await?;
                *renewed = true;
                let message =
                    format!("HTTP {status}: the plan's token was turned away, so it was refreshed");
                return Err(Failure {
                    kind: ErrorKind::Auth,
                    needs: None,
                    fits: None,
                    status: Some(status.as_u16()),
                    retryable: true,
                    retry_after: Some(Duration::ZERO),
                    server_wait: Some(Duration::ZERO),
                    max_attempts: None,
                    pre_stream: true,
                    message,
                });
            }
            return Err(classify(status, retry_after, &text));
        }

        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .map(|value| {
                value
                    .split(';')
                    .next()
                    .unwrap_or(value)
                    .trim()
                    .to_ascii_lowercase()
            });

        let ndjson = self.model.protocol == Protocol::CommandCode;
        if !ndjson
            && content_type
                .as_deref()
                .is_some_and(|content_type| content_type != "text/event-stream")
        {
            let body = body_text(&mut response).await;
            if let Some(reply) = parse_non_sse_completion(&self.model, &body) {
                return validate_reply(reply);
            }
            let message = format!(
                "HTTP {status}: content-type is {ct}, not an event stream: {}",
                excerpt(&body),
                ct = content_type.as_deref().unwrap_or_default()
            );
            return Err(Failure::of(
                ErrorKind::BadResponse,
                Some(status.as_u16()),
                false,
                message,
            ));
        }

        let mut parser: Box<dyn StreamParser> = match self.model.protocol {
            Protocol::OpenAi => Box::new(openai::Parser::new(&self.model.tool_names)),
            Protocol::Anthropic => Box::new(anthropic::Parser::new(&self.model.tool_names)),
            Protocol::Responses => Box::new(responses::Parser::new(&self.model)),
            Protocol::CommandCode => Box::new(commandcode::Parser::new(&self.model.tool_names)),
        };
        let mut reply = Reply::default();
        let mut stream = response.bytes_stream();
        let mut lines = SseLines::default();
        let mut head: Vec<u8> = Vec::new();
        let mut saw_event = false;
        let mut raw: Vec<u8> = Vec::new();
        let mut done = false;
        'stream: while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| {
                Failure::of(
                    ErrorKind::Transport,
                    None,
                    true,
                    format!("stream interrupted: {}", error_chain(&e)),
                )
            })?;
            if head.len() < EXCERPT_BYTES {
                let take = (EXCERPT_BYTES - head.len()).min(chunk.len());
                head.extend_from_slice(&chunk[..take]);
            }
            if !saw_event {
                const RAW_CAP: usize = 8 * 1024 * 1024;
                if raw.len() < RAW_CAP {
                    let take = (RAW_CAP - raw.len()).min(chunk.len());
                    raw.extend_from_slice(&chunk[..take]);
                }
            }
            lines.push(&chunk);
            while let Some(line) = lines.next_line() {
                let line = String::from_utf8_lossy(&line);
                if ndjson {
                    let data = line.trim();
                    if data.is_empty() {
                        continue;
                    }
                    saw_event = true;
                    raw.clear();
                    raw.shrink_to_fit();
                    let event: Value = serde_json::from_str(data).map_err(|e| {
                        Failure::of(
                            ErrorKind::BadResponse,
                            None,
                            true,
                            format!("malformed NDJSON: {e}"),
                        )
                    })?;
                    self.note_stream_id(&event);
                    parser.event(&event, &mut reply, on_delta)?;
                    continue;
                }
                let Some(data) = line.trim().strip_prefix("data:") else {
                    continue;
                };
                let data = data.trim();
                let Some(event) = parse_sse_data(data)? else {
                    parser.done();
                    done = true;
                    break 'stream;
                };
                if is_non_stream_completion(&event)
                    && let Some(full) = parse_non_sse_json(&self.model, data)
                {
                    saw_event = true;
                    raw.clear();
                    raw.shrink_to_fit();
                    if !full.text.is_empty() {
                        on_delta(Delta::Text(&full.text));
                    }
                    for call in &full.tool_calls {
                        on_delta(Delta::Tool(&call.arguments));
                    }
                    reply = full;
                    continue;
                }
                saw_event = true;
                raw.clear();
                raw.shrink_to_fit();
                self.note_stream_id(&event);
                parser.event(&event, &mut reply, on_delta)?;
            }
        }

        let tail = String::from_utf8_lossy(lines.rest()).trim().to_string();
        let mut tail_read = false;
        if !done && !tail.is_empty() {
            let data = if ndjson {
                Some(tail.as_str())
            } else {
                tail.strip_prefix("data:").map(str::trim)
            };
            if !ndjson && data == Some("[DONE]") {
                parser.done();
                tail_read = true;
            } else if let Some(Ok(event)) = data.map(serde_json::from_str::<Value>) {
                if is_non_stream_completion(&event)
                    && let Some(full) = parse_non_sse_json(&self.model, data.unwrap_or_default())
                {
                    if !full.text.is_empty() {
                        on_delta(Delta::Text(&full.text));
                    }
                    for call in &full.tool_calls {
                        on_delta(Delta::Tool(&call.arguments));
                    }
                    reply = full;
                    saw_event = true;
                    tail_read = true;
                    raw.clear();
                    raw.shrink_to_fit();
                } else {
                    parser.event(&event, &mut reply, on_delta)?;
                    saw_event = true;
                    tail_read = true;
                    raw.clear();
                    raw.shrink_to_fit();
                }
            }
        }
        if !saw_event {
            if let Some(reply) =
                parse_non_sse_completion(&self.model, &String::from_utf8_lossy(&raw))
            {
                return validate_reply(reply);
            }
            let noted = content_type.map_or(String::new(), |content_type| {
                format!(" (content-type {content_type})")
            });
            let message = format!(
                "HTTP {status}: the stream carried no events{noted}: {}",
                excerpt(&String::from_utf8_lossy(&head))
            );
            return Err(Failure::of(
                ErrorKind::BadResponse,
                Some(status.as_u16()),
                false,
                message,
            ));
        }
        if !tail_read {
            ensure_stream_consumed(lines.rest())?;
        }
        parser.finish(&mut reply)?;
        validate_reply(reply)
    }
}

impl Client {
    fn note_stream_id(&self, event: &Value) {
        if let Some(id) = event["id"].as_str()
            && !id.is_empty()
        {
            *self.stream_id.borrow_mut() = Some(id.to_string());
        }
    }
}

fn is_model_forbidden(failure: &Failure) -> bool {
    failure.status == Some(403) && !failure.message.to_ascii_lowercase().contains("key")
}

fn shares_cooldown(failure: &Failure) -> bool {
    failure.status == Some(429) || failure.kind == ErrorKind::RateLimited
}

fn retry_after(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    let header = |name: &str, unit: f64| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<f64>().ok())
            .and_then(|v| Duration::try_from_secs_f64(v / unit).ok())
    };
    header("retry-after-ms", 1000.0).or_else(|| header("retry-after", 1.0))
}

async fn plan_token(
    http: &reqwest::Client,
    plan: Plan,
    provider: &str,
    rejected: Option<&str>,
) -> Result<String, crate::login::TokenError> {
    match plan {
        Plan::ChatGpt => crate::login::chatgpt::access_token_for(http, provider, rejected).await,
        Plan::Grok => crate::login::grok::access_token_for(http, provider, rejected).await,
    }
}

fn is_non_stream_completion(event: &Value) -> bool {
    let Some(choice) = event.get("choices").and_then(|c| c.get(0)) else {
        return false;
    };
    choice.get("message").is_some() && choice.get("delta").is_none()
}

fn parse_non_sse_completion(model: &ResolvedModel, body: &str) -> Option<Reply> {
    let mut kept: Vec<&str> = Vec::new();
    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let data = trimmed
            .strip_prefix("data:")
            .map(str::trim)
            .unwrap_or(trimmed);
        if data == "[DONE]" {
            continue;
        }
        kept.push(trimmed);
    }
    let candidate = match kept.as_slice() {
        [] => return None,
        [one] => one
            .strip_prefix("data:")
            .map(str::trim)
            .unwrap_or(one)
            .to_string(),
        _ => kept.join("\n"),
    };
    parse_non_sse_json(model, &candidate).or_else(|| parse_non_sse_json(model, body.trim()))
}

fn parse_non_sse_json(model: &ResolvedModel, body: &str) -> Option<Reply> {
    let value: Value = serde_json::from_str(body.trim()).ok()?;
    value.get("choices")?.as_array()?;
    match model.protocol {
        Protocol::OpenAi | Protocol::CommandCode => {
            openai::parse_completion(&value, &model.tool_names).ok()
        }
        _ => None,
    }
}

fn parse_sse_data(data: &str) -> Result<Option<Value>, Failure> {
    if data == "[DONE]" {
        return Ok(None);
    }
    serde_json::from_str(data).map(Some).map_err(|e| {
        Failure::of(
            ErrorKind::BadResponse,
            None,
            true,
            format!("malformed SSE JSON: {e}"),
        )
    })
}

fn ensure_stream_consumed(buffer: &[u8]) -> Result<(), Failure> {
    if buffer.iter().all(|b| b.is_ascii_whitespace()) {
        Ok(())
    } else {
        Err(Failure::of(
            ErrorKind::BadResponse,
            None,
            true,
            "stream ended with unconsumed data".into(),
        ))
    }
}

fn validate_reply(mut reply: Reply) -> Result<Reply, Failure> {
    if let Some(reason) = reply.finish_reason.as_deref()
        && !matches!(reason, "stop" | "length" | "tool_calls")
    {
        let message = format!("response terminated abnormally: {reason}");
        match reason {
            "model_length" | "model_context_window_exceeded" => {
                if reply.text.trim().is_empty() && reply.tool_calls.is_empty() {
                    return Err(Failure::of(ErrorKind::Overflow, None, false, message));
                }
                reply.finish_reason = Some("length".into());
            }
            "insufficient_system_resource" | "error" | "overloaded" => {
                return Err(Failure::transient(message));
            }
            "refusal" | "content_filter" | "content-filter" | "safety" | "sensitive" => {
                return Err(Failure::refused(message));
            }
            _ => return Err(Failure::fatal(message)),
        }
    }
    if reply.text.trim().is_empty()
        && reply.tool_calls.is_empty()
        && reply.finish_reason.as_deref() != Some("length")
    {
        let what = match reply.reasoning_kept() {
            true => "reasoning-only response",
            false => "empty response",
        };
        let ended = match reply.finish_reason.as_deref() {
            Some(reason) => format!(" with finish reason `{reason}`"),
            None => " without a termination reason".into(),
        };

        let cost = format!(
            " ({} output tokens, {} reasoning)",
            reply.usage.completion, reply.usage.reasoning
        );
        return Err(Failure::transient(format!("{what}{ended}{cost}")));
    }
    Ok(reply)
}

fn strict_projection(messages: &[Value]) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::with_capacity(messages.len());
    let mut started = false;
    let mut calls: BTreeSet<String> = BTreeSet::new();
    let mut answered: BTreeSet<String> = BTreeSet::new();

    let mut seen: BTreeSet<&str> = BTreeSet::new();
    let mut resolved: BTreeSet<&str> = BTreeSet::new();
    for message in messages {
        for call in message["tool_calls"].as_array().into_iter().flatten() {
            seen.extend(call["id"].as_str());
        }
        if message["role"] == "tool"
            && let Some(id) = message["tool_call_id"].as_str()
            && seen.contains(id)
        {
            resolved.insert(id);
        }
    }
    for message in messages {
        let role = message["role"].as_str().unwrap_or_default();
        if role == "system" {
            if !started && out.is_empty() {
                out.push(message.clone());
            }
            continue;
        }
        if !started {
            if role != "user" {
                continue;
            }
            started = true;
        }
        match role {
            "tool" => {
                let id = message["tool_call_id"].as_str().unwrap_or_default();
                if id.is_empty() || !calls.contains(id) || !answered.insert(id.to_string()) {
                    continue;
                }
                let mut tool = message.clone();
                tool["tool_call_id"] = id.into();
                out.push(tool);
            }
            "assistant" => {
                let mut kept: Vec<Value> = Vec::new();
                for call in message["tool_calls"].as_array().into_iter().flatten() {
                    let id = call["id"].as_str().unwrap_or_default();
                    if resolved.contains(id) && calls.insert(id.to_string()) {
                        kept.push(call.clone());
                    }
                }
                let parts = nonempty_parts(message);
                if parts.is_empty() && kept.is_empty() {
                    continue;
                }
                match out.last_mut().filter(|last| last["role"] == "assistant") {
                    Some(last) => {
                        let mut merged = nonempty_parts(last);
                        merged.extend(parts);
                        last["content"] = parts_content(merged);
                        let mut tool_calls =
                            last["tool_calls"].as_array().cloned().unwrap_or_default();
                        tool_calls.extend(kept);
                        if !tool_calls.is_empty() {
                            last["tool_calls"] = Value::Array(tool_calls);
                        }
                        for (key, value) in extra_fields(message) {
                            match last.get_mut(key.as_str()) {
                                Some(Value::Array(existing)) => {
                                    if let Value::Array(more) = value {
                                        existing.extend(more);
                                    }
                                }
                                Some(_) => {}
                                None => last[key.as_str()] = value,
                            }
                        }
                    }
                    None => {
                        let mut assistant = message.clone();
                        assistant["content"] = parts_content(parts);
                        if let Some(object) = assistant.as_object_mut() {
                            object.remove("tool_calls");
                        }
                        if !kept.is_empty() {
                            assistant["tool_calls"] = Value::Array(kept);
                        }
                        out.push(assistant);
                    }
                }
            }
            role => {
                let parts = nonempty_parts(message);
                if parts.is_empty() {
                    continue;
                }
                match out.last_mut().filter(|last| last["role"] == role) {
                    Some(last) => {
                        let mut merged = nonempty_parts(last);
                        merged.extend(parts);
                        last["content"] = parts_content(merged);
                    }
                    None => {
                        let mut turn = message.clone();
                        turn["content"] = parts_content(parts);
                        out.push(turn);
                    }
                }
            }
        }
    }
    out
}

fn extra_fields(message: &Value) -> Vec<(String, Value)> {
    let mut fields: Vec<(String, Value)> = message
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(key, _)| !matches!(key.as_str(), "role" | "content" | "tool_calls"))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    fields.sort_by(|a, b| a.0.cmp(&b.0));
    fields
}

fn nonempty_parts(message: &Value) -> Vec<Value> {
    match &message["content"] {
        Value::String(text) if !text.trim().is_empty() => {
            vec![json!({"type": "text", "text": text})]
        }
        Value::String(_) | Value::Null => Vec::new(),
        Value::Array(parts) => parts
            .iter()
            .filter(|part| match part["type"].as_str() {
                Some("text") => part["text"]
                    .as_str()
                    .is_some_and(|text| !text.trim().is_empty()),
                _ => true,
            })
            .cloned()
            .collect(),
        _ => Vec::new(),
    }
}

fn parts_content(parts: Vec<Value>) -> Value {
    if parts.iter().any(|part| part["type"] != "text") {
        return Value::Array(parts);
    }
    let joined = parts
        .iter()
        .filter_map(|part| part["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    Value::String(joined)
}

pub fn truncate(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod projection {
    use super::*;

    fn messages(value: Value) -> Vec<Value> {
        value.as_array().cloned().unwrap()
    }

    #[test]
    fn the_projection_opens_on_the_user_turn_and_drops_empty_blocks() {
        let history = messages(json!([
            {"role": "system", "content": "sys"},
            {"role": "assistant", "content": "stray"},
            {"role": "user", "content": "  "},
            {"role": "user", "content": "hi"},
            {"role": "assistant", "content": ""},
        ]));
        assert_eq!(
            strict_projection(&history),
            messages(json!([
                {"role": "system", "content": "sys"},
                {"role": "user", "content": "hi"},
            ]))
        );
    }

    #[test]
    fn the_projection_merges_same_role_turns_and_keeps_tool_exchanges_unique() {
        let call = |id: &str, name: &str| json!({"id": id, "type": "function", "function": {"name": name, "arguments": "{}"}});
        let history = messages(json!([
            {"role": "user", "content": "one"},
            {"role": "user", "content": "two"},
            {"role": "assistant", "content": "a", "tool_calls": [call("x", "read"), call("x", "read")]},
            {
                "role": "assistant",
                "content": "b",
                "tool_calls": [call("x", "read"), call("y", "grep")],
                "reasoning_items": [{"type": "thinking", "thinking": "t"}],
            },
            {"role": "tool", "tool_call_id": "x", "content": "first"},
            {"role": "tool", "tool_call_id": "x", "content": "second"},
            {"role": "tool", "tool_call_id": "y", "content": "ok"},
            {"role": "tool", "tool_call_id": "z", "content": "orphan"},
        ]));
        let projected = strict_projection(&history);
        assert_eq!(projected.len(), 4, "{projected:?}");
        assert_eq!(projected[0], json!({"role": "user", "content": "one\ntwo"}));
        assert_eq!(projected[1]["role"], "assistant");
        assert_eq!(projected[1]["content"], "a\nb");
        let ids: Vec<&str> = projected[1]["tool_calls"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|call| call["id"].as_str())
            .collect();
        assert_eq!(ids, ["x", "y"]);
        assert_eq!(
            projected[1]["reasoning_items"],
            json!([{"type": "thinking", "thinking": "t"}])
        );
        assert_eq!(
            projected[2],
            json!({"role": "tool", "tool_call_id": "x", "content": "first"})
        );
        assert_eq!(
            projected[3],
            json!({"role": "tool", "tool_call_id": "y", "content": "ok"})
        );
    }

    #[test]
    fn the_projection_drops_a_call_no_result_answers() {
        let call = |id: &str| json!({"id": id, "type": "function", "function": {"name": "read", "arguments": "{}"}});
        let history = messages(json!([
            {"role": "user", "content": "go"},
            {"role": "assistant", "content": "reading", "tool_calls": [call("a"), call("lost")]},
            {"role": "tool", "tool_call_id": "a", "content": "ok"},
            {"role": "assistant", "content": "", "tool_calls": [call("gone")]},
            {"role": "user", "content": "next"},
        ]));
        assert_eq!(
            strict_projection(&history),
            messages(json!([
                {"role": "user", "content": "go"},
                {"role": "assistant", "content": "reading", "tool_calls": [call("a")]},
                {"role": "tool", "tool_call_id": "a", "content": "ok"},
                {"role": "user", "content": "next"},
            ]))
        );
    }

    #[test]
    fn the_projection_keeps_image_parts_and_drops_empty_text_before_them() {
        let history = messages(json!([
            {"role": "user", "content": [
                {"type": "text", "text": "  "},
                {"type": "text", "text": "look"},
                {"type": "image_url", "image_url": {"url": "data:x"}},
            ]},
        ]));
        assert_eq!(
            strict_projection(&history),
            messages(json!([
                {"role": "user", "content": [
                    {"type": "text", "text": "look"},
                    {"type": "image_url", "image_url": {"url": "data:x"}},
                ]},
            ]))
        );
    }
}
