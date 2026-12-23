use super::super::*;

pub(in crate::tui) struct ProviderFlow {
    pub(in crate::tui) preset: String,

    pub(in crate::tui) protocol: Option<String>,
    pub(in crate::tui) endpoint: Option<String>,
    pub(in crate::tui) name: Option<String>,
    pub(in crate::tui) extra: Option<String>,
    pub(in crate::tui) step: ProviderStep,
    pub(in crate::tui) named: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::tui) enum ProviderStep {
    Preset,
    Custom,
    Extra,
    KeyName(String),
    KeySecret(String, Option<String>),
    RenameKey(String, usize),
    NamedName(String),
    NamedKey(String, String),
}

impl ProviderFlow {
    fn new(preset: String, extra: Option<String>, step: ProviderStep) -> Self {
        Self {
            preset,
            protocol: None,
            endpoint: None,
            name: None,
            extra,
            step,
            named: None,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(in crate::tui) enum ProviderArg {
    Add,
    AddKey,
    Keys,
    RemoveKey(usize),
}

pub(in crate::tui) fn parse_arg(arg: &str) -> Result<(String, ProviderArg), String> {
    let words: Vec<&str> = arg.split_whitespace().collect();
    let usage = || {
        "Use /provider <name> key, /provider <name> keys or /provider <name> key remove <n>."
            .to_string()
    };
    match words.as_slice() {
        [] => Ok((String::new(), ProviderArg::Add)),
        [name] => Ok((name.to_string(), ProviderArg::Add)),
        [name, "key"] => Ok((name.to_string(), ProviderArg::AddKey)),
        [name, "keys"] => Ok((name.to_string(), ProviderArg::Keys)),
        [name, "key", "remove", n] => n
            .parse::<usize>()
            .map(|n| (name.to_string(), ProviderArg::RemoveKey(n)))
            .map_err(|_| usage()),
        _ => Err(usage()),
    }
}

pub(in crate::tui) struct CustomFlow {
    pub(in crate::tui) name: String,
    pub(in crate::tui) protocol: String,
    pub(in crate::tui) endpoint: String,
    pub(in crate::tui) key: String,
}

fn provider_question(preset: &str) -> &'static str {
    match preset {
        "muse-code" => "Muse Code API key:",
        "opencode-go" => "OpenCode Go API key:",
        "command-code" => "Command Code API key:",
        "anthropic" => "Anthropic API key:",
        "gemini" => "Gemini API key:",
        "grok" => "xAI API key:",
        "kimi" => "Kimi API key:",
        "mimo" => "MiMo API key:",
        "minimax" => "MiniMax API key:",
        "qwen" => "Qwen API key:",
        "stepfun" => "StepFun API key:",
        "unisound" => "Unisound API key:",
        "zai" => "Z.AI API key:",
        "custom" => "API protocol:",
        _ => "",
    }
}

fn provider_setup(preset: &str) -> (&'static str, &'static str) {
    let note = match preset {
        "opencode-go" => {
            "Writes an `opencode-go` provider with the key, and the models Go serves. Usage: https://opencode.ai/console"
        }
        "command-code" => {
            "Writes a `commandcode` provider with the key, and the models the subscription serves. `killi login command-code` signs in with the browser instead."
        }
        "anthropic" => crate::config::ANTHROPIC_ABOUT,
        "gemini" => crate::config::GEMINI_ABOUT,
        "grok" => crate::config::GROK_ABOUT,
        "kimi" => crate::config::KIMI_ABOUT,
        "mimo" => crate::config::MIMO_ABOUT,
        "minimax" => crate::config::MINIMAX_ABOUT,
        "qwen" => crate::config::QWEN_ABOUT,
        "stepfun" => crate::config::STEPFUN_ABOUT,
        "unisound" => crate::config::UNISOUND_ABOUT,
        "zai" => crate::config::ZAI_ABOUT,
        "custom" => crate::config::CUSTOM_ABOUT,
        _ => crate::config::MUSE_ABOUT,
    };
    (note, provider_question(preset))
}

fn suggested_provider_name(known: &[String], preset: &str) -> String {
    std::iter::once(preset.to_string())
        .chain((2..).map(|n| format!("{preset}-{n}")))
        .find(|name| !known.iter().any(|taken| taken == name))
        .unwrap_or_else(|| format!("{preset}-2"))
}

impl App {
    pub(in crate::tui) fn open_provider_picker(&mut self, config: &crate::config::Config) {
        self.known_providers = config.providers.keys().cloned().collect();
        self.provider_kinds = config
            .providers
            .values()
            .map(|provider| provider.kind.clone())
            .collect();
        self.key_menu_rows = config
            .providers
            .iter()
            .map(|(name, provider)| (name.clone(), provider.ring(name).rows()))
            .collect();
        let mark = |on: bool| if on { " · signed in" } else { "" };
        let has = |ours: fn(&crate::config::Provider) -> bool| {
            config.find_provider(ours).is_some_and(|(_, key)| key)
        };
        let presets: [(&str, &str, bool); 14] = [
            (
                "muse-code",
                "Meta's Muse Code subscription, with the key from the muse CLI",
                has(crate::config::muse_ours),
            ),
            (
                "opencode-go",
                "OpenCode Go, with the API key from its console",
                crate::login::opencode_go_signed_in(),
            ),
            (
                "command-code",
                "Command Code, with the API key from its account",
                crate::login::commandcode_signed_in(),
            ),
            (
                "anthropic",
                "Anthropic's API, with your API key",
                has(crate::config::anthropic_ours),
            ),
            (
                "gemini",
                "Google's Gemini API, with your AI Studio key",
                has(crate::config::gemini_ours),
            ),
            (
                "grok",
                "xAI's Grok API, with your API key",
                has(crate::config::grok_ours),
            ),
            (
                "kimi",
                "Kimi's coding plan, with your API key",
                has(crate::config::kimi_ours),
            ),
            (
                "mimo",
                "Xiaomi's MiMo, with your API key",
                has(crate::config::mimo_ours),
            ),
            (
                "minimax",
                "MiniMax, with your API key",
                has(crate::config::minimax_ours),
            ),
            (
                "qwen",
                "Qwen, with your API key",
                has(crate::config::qwen_ours),
            ),
            (
                "stepfun",
                "StepFun, with your API key",
                has(crate::config::stepfun_ours),
            ),
            (
                "unisound",
                "Unisound, with your API key",
                has(crate::config::unisound_ours),
            ),
            (
                "zai",
                "Zhipu's Z.AI, with your API key",
                has(crate::config::zai_ours),
            ),
            (
                "custom",
                "any OpenAI- or Anthropic-compatible endpoint; its models are picked from the list it serves",
                false,
            ),
        ];
        let mut options: Vec<(String, String, PickerChoice)> = presets
            .into_iter()
            .map(|(name, blurb, on)| {
                (
                    name.to_string(),
                    format!("{blurb}{}", mark(on)),
                    PickerChoice::Provider(name.into()),
                )
            })
            .collect();
        for (name, provider) in &config.providers {
            let ring = provider.ring(name);
            options.push((
                format!("{name} (configured)"),
                format!("{} key(s), {} · open Keys", ring.len(), provider.kind),
                PickerChoice::ProviderMenu(name.clone()),
            ));
        }
        self.picker = Some(Picker::new("Provider to add or open".into(), options, 0));
    }

    pub(in crate::tui) fn refresh_key_menu_rows(
        &mut self,
        config: &crate::config::Config,
        name: &str,
    ) {
        if let Some(provider) = config.providers.get(name) {
            self.key_menu_rows
                .insert(name.to_string(), provider.ring(name).rows());
        }
        self.known_providers = config.providers.keys().cloned().collect();
        self.provider_kinds = config
            .providers
            .values()
            .map(|provider| provider.kind.clone())
            .collect();
    }

    fn show_subpicker(&mut self, picker: Picker) {
        match self.picker.as_mut() {
            Some(current) => current.push(picker),
            None => self.picker = Some(picker),
        }
    }

    pub(in crate::tui) fn open_provider_menu(&mut self, name: &str) {
        let options = vec![
            (
                "Keys".into(),
                "show keys, their state and live sessions".into(),
                PickerChoice::KeysMenu(name.into()),
            ),
            (
                "Add key".into(),
                "give it a name, then a key or an env var".into(),
                PickerChoice::ProviderAddKey(name.into()),
            ),
            ("Back".into(), String::new(), PickerChoice::Back),
        ];
        self.show_subpicker(Picker::new(name.to_string(), options, 0));
    }

    pub(in crate::tui) fn open_keys_menu(&mut self, name: &str) {
        let rows = self.key_menu_rows.get(name).cloned().unwrap_or_default();
        let mut options: Vec<(String, String, PickerChoice)> = rows
            .iter()
            .enumerate()
            .map(|(index, row)| {
                (
                    format!("{} · {}", row.label, row.state),
                    format!("{} live session(s)", row.sessions),
                    PickerChoice::KeyMenu(name.into(), index),
                )
            })
            .collect();
        options.push((
            "Add key".into(),
            "give it a name, then a key or an env var".into(),
            PickerChoice::ProviderAddKey(name.into()),
        ));
        options.push(("Back".into(), String::new(), PickerChoice::Back));
        self.show_subpicker(Picker::new(format!("{name} keys"), options, 0));
    }

    pub(in crate::tui) fn open_key_menu(&mut self, name: &str, index: usize) {
        let row = self
            .key_menu_rows
            .get(name)
            .and_then(|rows| rows.get(index));
        let switch = match row {
            Some(row) if row.off => ("Switch on", "on"),
            _ => ("Switch off", "off"),
        };
        let mut options = vec![
            (
                switch.0.into(),
                String::new(),
                PickerChoice::KeyAction(name.into(), index, switch.1),
            ),
            (
                "Move up".into(),
                String::new(),
                PickerChoice::KeyAction(name.into(), index, "up"),
            ),
            (
                "Move down".into(),
                String::new(),
                PickerChoice::KeyAction(name.into(), index, "down"),
            ),
            (
                "Rename".into(),
                String::new(),
                PickerChoice::KeyAction(name.into(), index, "rename"),
            ),
            (
                "Remove".into(),
                String::new(),
                PickerChoice::KeyAction(name.into(), index, "remove"),
            ),
            ("Back".into(), String::new(), PickerChoice::Back),
        ];
        if index == 0 {
            options.remove(1);
        }
        self.show_subpicker(Picker::new(
            format!("{name} · key {}", index + 1),
            options,
            0,
        ));
    }

    pub(in crate::tui) fn provider_pick(&mut self, preset: &str) {
        if provider_question(preset).is_empty() {
            return self.error(
                "Pick one of: /provider anthropic, gemini, grok, kimi, mimo, minimax, qwen, stepfun, unisound, zai, muse-code, opencode-go, command-code or custom.",
            );
        }
        let (note, question) = provider_setup(preset);
        self.begin(Kind::Note);
        self.emit(Line::Words(format!("{DIM}{note}{RESET}"), 2));
        let exists = preset != "custom"
            && self
                .provider_kinds
                .iter()
                .any(|kind| preset_kind_matches(preset, kind));
        if exists {
            let suggestion = suggested_provider_name(&self.known_providers, preset);
            self.provider = Some(ProviderFlow::new(
                preset.to_string(),
                None,
                ProviderStep::NamedName(preset.to_string()),
            ));
            return self.search_ask("Provider name for this one:", Some(&suggestion), false);
        }
        self.provider = Some(ProviderFlow::new(
            preset.to_string(),
            None,
            if preset == "custom" {
                ProviderStep::Custom
            } else {
                ProviderStep::Preset
            },
        ));
        if preset == "custom" {
            self.custom_protocol_question();
        } else {
            self.search_ask(question, None, true);
        }
    }

    pub(in crate::tui) fn provider_pick_with_config(
        &mut self,
        preset: &str,
        config: &crate::config::Config,
    ) {
        self.known_providers = config.providers.keys().cloned().collect();
        self.provider_kinds = config
            .providers
            .values()
            .map(|provider| provider.kind.clone())
            .collect();
        self.key_menu_rows = config
            .providers
            .iter()
            .map(|(name, provider)| (name.clone(), provider.ring(name).rows()))
            .collect();
        self.provider_pick(preset);
    }

    pub(in crate::tui) fn provider_add_key(&mut self, config: &crate::config::Config, name: &str) {
        if !config.providers.contains_key(name) {
            return self.error(&format!(
                "Provider `{name}` is not configured yet; /provider adds one first."
            ));
        }
        self.provider = Some(ProviderFlow::new(
            name.to_string(),
            Some(name.to_string()),
            ProviderStep::Extra,
        ));
        self.begin(Kind::Note);
        self.emit(Line::Words(
            format!("{DIM}Adds one more key under api_keys in [providers.{name}]; the key is written unseen and kept out of the transcript.{RESET}"),
            2,
        ));
        self.search_ask(&format!("One more API key for {name}:"), None, true);
    }

    fn extra_key_answer(&mut self, flow: ProviderFlow, name: &str, answer: &str) {
        let answer = answer.trim();
        if answer.is_empty() {
            self.provider = Some(flow);
            self.error("Paste the key; nothing was changed.");
            return self.search_ask(&format!("One more API key for {name}:"), None, true);
        }
        self.commit(format!("  {FIN}->{RESET} (set)"));
        self.next_input = Some(Input::ProviderKey(name.to_string(), answer.to_string()));
    }

    pub(in crate::tui) fn provider_keys(&mut self, config: &crate::config::Config, name: &str) {
        let Some(provider) = config.providers.get(name) else {
            return self.error(&format!("Provider `{name}` is not configured yet."));
        };
        let ring = provider.ring(name);
        if ring.is_empty() {
            return self.notice(&format!(
                "{name} has no key yet; /provider {name} key adds one."
            ));
        }
        self.notice(&format!(
            "{name}: {} key(s), {}",
            ring.len(),
            provider.key_pick.unwrap_or_default().label()
        ));
        for line in ring.status() {
            self.notice(&line);
        }
    }

    pub(in crate::tui) fn begin_key_add(&mut self, provider: &str) {
        self.provider = Some(ProviderFlow::new(
            provider.to_string(),
            None,
            ProviderStep::KeyName(provider.to_string()),
        ));
        self.begin(Kind::Note);
        self.emit(Line::Words(
            format!("{DIM}The key is written under [[providers.{provider}.keys]] and kept out of the transcript.{RESET}"),
            2,
        ));
        self.search_ask("Key name (blank for none):", None, false);
    }

    pub(in crate::tui) fn begin_key_rename(&mut self, provider: &str, index: usize) {
        self.provider = Some(ProviderFlow::new(
            provider.to_string(),
            None,
            ProviderStep::RenameKey(provider.to_string(), index),
        ));
        self.search_ask("New name for this key:", None, false);
    }

    fn custom_protocol_question(&mut self) {
        self.search_question("API protocol:", vec!["openai".into(), "anthropic".into()]);
    }

    pub(in crate::tui) fn provider_answer(&mut self, flow: ProviderFlow, answer: &str) {
        match &flow.step {
            ProviderStep::KeyName(provider) => {
                let name = answer.trim();
                let name = (!name.is_empty()).then(|| name.to_string());
                let provider = provider.clone();
                self.commit(format!(
                    "  {FIN}↳{RESET} {}",
                    name.as_deref().unwrap_or("(none)")
                ));
                self.provider = Some(ProviderFlow::new(
                    provider.clone(),
                    None,
                    ProviderStep::KeySecret(provider, name),
                ));
                return self.search_ask(
                    "Paste the key, or name an environment variable:",
                    None,
                    true,
                );
            }
            ProviderStep::KeySecret(provider, name) => {
                let (key, key_env) = split_key_or_env(answer.trim());
                if key.is_none() && key_env.is_none() {
                    self.provider = Some(flow);
                    self.error(
                        "Paste the key or name an environment variable; nothing was changed.",
                    );
                    return self.search_ask(
                        "Paste the key, or name an environment variable:",
                        None,
                        true,
                    );
                }
                self.commit(format!("  {FIN}->{RESET} (set)"));
                self.next_input = Some(Input::ProviderKeyAdd(
                    provider.clone(),
                    name.clone(),
                    key,
                    key_env,
                ));
                return;
            }
            ProviderStep::RenameKey(provider, index) => {
                let name = answer.trim();
                let name = (!name.is_empty()).then(|| name.to_string());
                self.commit(format!(
                    "  {FIN}->{RESET} {}",
                    name.as_deref().unwrap_or("(none)")
                ));
                self.next_input = Some(Input::ProviderKeyAction(
                    provider.clone(),
                    *index,
                    "rename",
                    name,
                ));
                return;
            }
            ProviderStep::NamedName(preset) => {
                let wanted = answer.trim();
                let name = if wanted.is_empty() {
                    suggested_provider_name(&self.known_providers, preset)
                } else {
                    crate::config::custom_name(wanted)
                };
                self.commit(format!("  {FIN}↳{RESET} {}", text::sanitize(&name)));
                let question = provider_question(preset);
                let mut flow = ProviderFlow::new(
                    preset.clone(),
                    None,
                    ProviderStep::NamedKey(preset.clone(), name.clone()),
                );
                flow.named = Some(name);
                self.provider = Some(flow);
                return self.search_ask(question, None, true);
            }
            ProviderStep::NamedKey(preset, name) => {
                let answer = answer.trim();
                if answer.is_empty() {
                    let preset = preset.clone();
                    self.provider = Some(flow);
                    self.error("Paste the key; nothing was changed.");
                    return self.search_ask(provider_question(&preset), None, true);
                }
                self.commit(format!("  {FIN}↳{RESET} (set)"));
                self.next_input = Some(Input::ProviderNamed(
                    preset.clone(),
                    name.clone(),
                    answer.to_string(),
                ));
                return;
            }
            ProviderStep::Extra => {
                if let Some(name) = flow.extra.clone() {
                    return self.extra_key_answer(flow, &name, answer);
                }
            }
            ProviderStep::Custom => return self.custom_answer(flow, answer),
            ProviderStep::Preset => {}
        }
        let answer = answer.trim();
        if answer.is_empty() {
            let preset = flow.preset.clone();
            self.provider = Some(flow);
            self.error("Paste the key; nothing was changed.");
            return self.search_ask(provider_question(&preset), None, true);
        }
        self.commit(format!("  {FIN}↳{RESET} (set)"));
        self.next_input = Some(Input::Provider(flow.preset, answer.to_string()));
    }

    pub(in crate::tui) fn custom_answer(&mut self, mut flow: ProviderFlow, answer: &str) {
        let answer = answer.trim();
        if flow.protocol.is_none() {
            if answer != "openai" && answer != "anthropic" {
                self.error("Pick openai or anthropic.");
                self.provider = Some(flow);
                return self.custom_protocol_question();
            }
            self.commit(format!("  {FIN}↳{RESET} {answer}"));
            flow.protocol = Some(answer.to_string());
            self.provider = Some(flow);
            let question = if answer == "anthropic" {
                "Base URL, such as https://api.anthropic.com:"
            } else {
                "Base URL, such as https://api.openai.com/v1:"
            };
            return self.search_ask(question, None, false);
        }
        if flow.endpoint.is_none() {
            let protocol = flow.protocol.clone().expect("the protocol was answered");
            let question = if protocol == "anthropic" {
                "Base URL, such as https://api.anthropic.com:"
            } else {
                "Base URL, such as https://api.openai.com/v1:"
            };
            if !(answer.starts_with("http://") || answer.starts_with("https://")) {
                self.error("The endpoint is its URL, starting http:// or https://.");
                self.provider = Some(flow);
                return self.search_ask(question, Some(answer), false);
            }

            let url = answer.trim_end_matches('/');
            let url = if protocol == "anthropic" {
                url.strip_suffix("/v1").unwrap_or(url)
            } else {
                url
            };
            self.commit(format!("  {FIN}↳{RESET} {}", text::sanitize(url)));
            flow.endpoint = Some(url.to_string());
            self.provider = Some(flow);
            let suggested = crate::config::custom_suggested_name(url);
            return self.search_ask(
                "Provider name, as /model lists its models:",
                Some(&suggested),
                false,
            );
        }
        if flow.name.is_none() {
            let suggested = crate::config::custom_suggested_name(
                flow.endpoint.as_deref().expect("the endpoint was answered"),
            );
            let name = if answer.is_empty() {
                suggested
            } else {
                crate::config::custom_name(answer)
            };
            self.commit(format!("  {FIN}↳{RESET} {}", text::sanitize(&name)));
            flow.name = Some(name);
            self.provider = Some(flow);
            return self.search_ask("API key:", None, true);
        }
        if answer.is_empty() {
            self.error("Paste the key; nothing was changed.");
            self.provider = Some(flow);
            return self.search_ask("API key:", None, true);
        }
        self.commit(format!("  {FIN}↳{RESET} (set)"));
        self.next_input = Some(Input::CustomFetch(CustomFlow {
            name: flow.name.clone().expect("the name was answered"),
            protocol: flow.protocol.clone().expect("the protocol was answered"),
            endpoint: flow.endpoint.clone().expect("the endpoint was answered"),
            key: answer.to_string(),
        }));
    }

    pub(in crate::tui::picker) fn custom_cancelled(&mut self) {
        if self.custom.take().is_some() {
            self.notice("/provider custom cancelled; nothing was changed.");
        }
    }
}

fn preset_kind_matches(preset: &str, kind: &str) -> bool {
    let expected = match preset {
        "muse-code" => "openai_responses",
        "opencode-go" => "openai",
        "command-code" => "commandcode",
        "anthropic" | "minimax" => "anthropic",
        "gemini" | "kimi" | "mimo" | "qwen" | "stepfun" | "unisound" | "zai" => "openai",
        "grok" => "xai",
        _ => return false,
    };
    expected == kind
        || (preset == "muse-code" && kind == "muse")
        || (preset == "grok" && kind == "grok")
}

fn split_key_or_env(answer: &str) -> (Option<String>, Option<String>) {
    let var = answer.strip_prefix('$').unwrap_or(answer);
    let env_like = !var.is_empty()
        && var
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        && var
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_');
    if env_like {
        (None, Some(var.to_string()))
    } else {
        (Some(answer.to_string()), None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_env_var_name_or_a_key_is_told_apart() {
        assert_eq!(
            split_key_or_env("MY_API_KEY"),
            (None, Some("MY_API_KEY".into()))
        );
        assert_eq!(
            split_key_or_env("$OPENCODE_API_KEY"),
            (None, Some("OPENCODE_API_KEY".into()))
        );
        assert_eq!(
            split_key_or_env("sk-secret-123"),
            (Some("sk-secret-123".into()), None)
        );
    }

    #[test]
    fn a_second_provider_of_a_kind_gets_the_next_suggestion() {
        assert_eq!(
            suggested_provider_name(&["opencode-go".into()], "opencode-go"),
            "opencode-go-2"
        );
        assert_eq!(
            suggested_provider_name(
                &["opencode-go".into(), "opencode-go-2".into()],
                "opencode-go"
            ),
            "opencode-go-3"
        );
        assert!(preset_kind_matches("opencode-go", "openai"));
        assert!(!preset_kind_matches("anthropic", "openai"));
    }
}
