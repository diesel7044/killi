use super::super::*;
use crate::config::{EditableKey, KeyEdit};

#[allow(clippy::too_many_arguments)]
pub(in crate::tui) async fn provider_add(
    app: &mut App,
    session: &mut Setup,
    agent: &mut Agent,
    keys: &mut EventStream,
    rx: &mut mpsc::UnboundedReceiver<Event>,
    preset: &str,
    name: Option<&str>,
    key: &str,
) -> Result<()> {
    let outcome = Rc::new(RefCell::new(None));
    let slot = outcome.clone();
    let (preset, name, key) = (
        preset.to_string(),
        name.map(str::to_string),
        key.to_string(),
    );
    command_turn(app, keys, rx, async move {
        *slot.borrow_mut() = Some(match preset.as_str() {
            "opencode-go" => match &name {
                Some(name) => crate::login::opencode_go_add_named(Some(name.as_str()), Some(&key))
                    .await
                    .map(|go| (go.added, go.notes)),
                None => crate::login::opencode_go_add(Some(&key))
                    .await
                    .map(|go| (go.added, go.notes)),
            },
            "command-code" => match &name {
                Some(name) => crate::login::commandcode_add_named(Some(name.as_str()), &key)
                    .await
                    .map(|code| (code.added, code.notes)),
                None => crate::login::commandcode_add(&key)
                    .await
                    .map(|code| (code.added, code.notes)),
            },
            "anthropic" => crate::config::add_anthropic_named(name.as_deref(), &key)
                .map(|added| (added, Vec::new())),
            "gemini" => crate::config::add_gemini_named(name.as_deref(), &key)
                .map(|added| (added, Vec::new())),
            "grok" => crate::config::add_grok_named(name.as_deref(), &key)
                .map(|added| (added, Vec::new())),
            "kimi" => crate::config::add_kimi_named(name.as_deref(), &key)
                .map(|added| (added, Vec::new())),
            "mimo" => crate::config::add_mimo_named(name.as_deref(), &key)
                .map(|added| (added, Vec::new())),
            "minimax" => crate::config::add_minimax_named(name.as_deref(), &key)
                .map(|added| (added, Vec::new())),
            "qwen" => crate::config::add_qwen_named(name.as_deref(), &key)
                .map(|added| (added, Vec::new())),
            "stepfun" => crate::config::add_stepfun_named(name.as_deref(), &key)
                .map(|added| (added, Vec::new())),
            "unisound" => crate::config::add_unisound_named(name.as_deref(), &key)
                .map(|added| (added, Vec::new())),
            "zai" => crate::config::add_zai_named(name.as_deref(), &key)
                .await
                .map(|added| (added, Vec::new())),
            _ => crate::config::add_muse_named(name.as_deref(), &key)
                .map(|added| (added, Vec::new())),
        });
        Ok((String::new(), Stop::Completed))
    })
    .await?;
    let Some(outcome) = outcome.take() else {
        return Ok(());
    };
    provider_written(app, session, agent, outcome);
    Ok(())
}

pub(in crate::tui) async fn provider_custom(
    app: &mut App,
    keys: &mut EventStream,
    rx: &mut mpsc::UnboundedReceiver<Event>,
    flow: CustomFlow,
) -> Result<()> {
    let outcome = Rc::new(RefCell::new(None));
    let slot = outcome.clone();

    let (ask, kept) = (
        (
            flow.protocol.clone(),
            flow.endpoint.clone(),
            flow.key.clone(),
        ),
        flow,
    );
    command_turn(app, keys, rx, async move {
        let (protocol, endpoint, key) = ask;
        *slot.borrow_mut() = Some(crate::config::custom_served(&protocol, &endpoint, &key).await);
        Ok((String::new(), Stop::Completed))
    })
    .await?;
    let Some(ids) = outcome.take() else {
        return Ok(());
    };
    match ids {
        Err(e) => app.error_from("/provider", &e),
        Ok(ids) => {
            app.notice(&format!(
                "The endpoint lists {}.",
                crate::tools::count(ids.len(), "model")
            ));
            app.custom = Some(kept);
            let options: Vec<_> = ids
                .into_iter()
                .map(|id| (id, String::new(), PickerChoice::Stay))
                .collect();
            let mut picker = Picker::new("Models to add".into(), options, 0);
            picker.multi = Some(MultiFor::CustomModels);
            app.picker = Some(picker);
        }
    }
    Ok(())
}

pub(in crate::tui) async fn provider_custom_add(
    app: &mut App,
    session: &mut Setup,
    agent: &mut Agent,
    keys: &mut EventStream,
    rx: &mut mpsc::UnboundedReceiver<Event>,
    flow: CustomFlow,
    models: Vec<String>,
) -> Result<()> {
    let outcome = Rc::new(RefCell::new(None));
    let slot = outcome.clone();
    let CustomFlow {
        name,
        protocol,
        endpoint,
        key,
    } = flow;
    command_turn(app, keys, rx, async move {
        *slot.borrow_mut() = Some(
            crate::config::add_custom(&name, &protocol, &endpoint, &key, &models)
                .map(|added| (added, Vec::new())),
        );
        Ok((String::new(), Stop::Completed))
    })
    .await?;
    let Some(outcome) = outcome.take() else {
        return Ok(());
    };
    provider_written(app, session, agent, outcome);
    Ok(())
}

pub(in crate::tui) fn provider_key_add(
    app: &mut App,
    session: &mut Setup,
    agent: &mut Agent,
    name: &str,
    key: &str,
) {
    let path = crate::config::killi_home().join("config.toml");
    let added = crate::config::add_provider_key(&path, name, key);
    match added {
        Ok(false) => app.notice(&format!("{name} already has that key.")),
        Ok(true) => provider_key_changed(app, session, agent, name),
        Err(e) => app.error_from("/provider key", &e),
    }
}

pub(in crate::tui) fn provider_key_add_named(
    app: &mut App,
    session: &mut Setup,
    agent: &mut Agent,
    name: &str,
    key_name: Option<String>,
    key: Option<String>,
    key_env: Option<String>,
) {
    let path = crate::config::killi_home().join("config.toml");
    let edit = KeyEdit::Add(EditableKey {
        name: key_name,
        key,
        key_env,
        off: false,
    });
    match crate::config::apply_key_edit(&path, name, edit) {
        Ok(()) => provider_key_changed(app, session, agent, name),
        Err(e) => app.error_from("/provider key", &e),
    }
}

pub(in crate::tui) fn provider_key_action(
    app: &mut App,
    session: &mut Setup,
    agent: &mut Agent,
    name: &str,
    index: usize,
    action: &'static str,
    arg: Option<String>,
) {
    let edit = match action {
        "off" => KeyEdit::SetOff(index, true),
        "on" => KeyEdit::SetOff(index, false),
        "up" => KeyEdit::Move(index, index.saturating_sub(1)),
        "down" => KeyEdit::Move(index, index + 1),
        "rename" => KeyEdit::Rename(index, arg),
        "remove" => KeyEdit::Remove(index),
        _ => return app.error(&format!("unknown key action `{action}`")),
    };
    let path = crate::config::killi_home().join("config.toml");
    match crate::config::apply_key_edit(&path, name, edit) {
        Ok(()) => provider_key_changed(app, session, agent, name),
        Err(e) => app.error_from("/provider key", &e),
    }
}

pub(in crate::tui) fn provider_key_remove(
    app: &mut App,
    session: &mut Setup,
    agent: &mut Agent,
    name: &str,
    number: usize,
) {
    if number == 0 {
        return app.error("Keys are numbered from 1: /provider keys lists them.");
    }
    let config = session.config();
    let Some(provider) = config.providers.get(name) else {
        return app.error(&format!("Provider `{name}` is not configured yet."));
    };
    let entries = provider.keyed_entries();
    let Some((_, source)) = entries.get(number - 1) else {
        return app.error(&format!("{name} has no key {number}."));
    };
    let source = match source {
        crate::config::KeySource::Inline(index) => *index,
        crate::config::KeySource::First => {
            let where_set = match &provider.api_key_env {
                Some(var) => format!("api_key_env = \"{var}\""),
                None => "api_key".to_string(),
            };
            return app.error(&format!(
                "key 1 is set by {where_set} under [providers.{name}] in {}; edit that line to remove it.",
                crate::config::place::display(&crate::config::killi_home().join("config.toml"))
            ));
        }
        crate::config::KeySource::Env(index) => {
            let var = provider
                .api_key_envs
                .get(*index)
                .map(String::as_str)
                .unwrap_or_default();
            return app.error(&format!(
                "key {number} is set by api_key_envs entry {} ({var}) under [providers.{name}] in {}; edit that line to remove it.",
                index + 1,
                crate::config::place::display(&crate::config::killi_home().join("config.toml"))
            ));
        }
        crate::config::KeySource::Named(_) => {
            return app.error(&format!(
                "key {number} is a named key; remove it from the Keys menu under /provider {name}."
            ));
        }
    };
    let path = crate::config::killi_home().join("config.toml");
    match crate::config::remove_provider_key_at(&path, name, source) {
        Ok(()) => provider_key_changed(app, session, agent, name),
        Err(e) => app.error_from("/provider key remove", &e),
    }
}

fn provider_key_changed(app: &mut App, session: &mut Setup, agent: &mut Agent, name: &str) {
    if let Err(e) = session.reload() {
        return app.error_from("/reload", &e);
    }
    let config = session.config();
    app.refresh_key_menu_rows(config, name);
    let ring = config
        .providers
        .get(name)
        .map(|provider| provider.ring(name));
    if let Some(ring) = ring {
        app.notice(&format!(
            "{name} now has {} key(s), key {} in use; new requests use them at once.",
            ring.len(),
            ring.current_number()
        ));
    }
    let alias = agent.model_alias().to_string();
    if session
        .config()
        .models
        .get(&alias)
        .is_some_and(|model| model.provider == name)
        && let Ok(client) = session.config().resolve(Some(&alias)).and_then(Client::new)
        && let Err(e) = agent.switch_model(client)
    {
        app.error_report(&e);
    }
    app.show_model(agent, session.config());
}

fn provider_written(
    app: &mut App,
    session: &mut Setup,
    agent: &mut Agent,
    outcome: anyhow::Result<(crate::config::Added, Vec<String>)>,
) {
    match outcome {
        Err(e) => app.error_from("/provider", &e),
        Ok((added, notes)) => {
            if added.aliases.is_empty() {
                app.notice("Its models are already in the config; /model picks one.");
            } else {
                app.notice(&format!(
                    "Added {} — /model picks one.",
                    added.aliases.join(", ")
                ));
                if let Some(default) = &added.starts_on {
                    app.notice(&format!(
                        "killi starts on `{default}`; /model picks another."
                    ));
                }
            }
            if let Some(note) = added.repair_note() {
                app.notice(&note);
            }
            if !added.dropped.is_empty() {
                app.notice(&format!(
                    "Removed models no longer served: {}.",
                    added.dropped.join(", ")
                ));
            }
            for note in &added.notes {
                app.notice(note);
            }
            for note in &notes {
                app.notice(note);
            }
            if let Err(e) = session.reload() {
                app.error_from("/reload", &e);
                return;
            }
            app.refresh_key_menu_rows(session.config(), &added.provider);
            let alias = agent.model_alias().to_string();
            let on_it = session
                .config()
                .models
                .get(&alias)
                .is_some_and(|model| model.provider == added.provider);
            if on_it {
                match session.config().resolve(Some(&alias)).and_then(Client::new) {
                    Ok(client) => match agent.switch_model(client) {
                        Ok(()) => {
                            app.show_model(agent, session.config());
                            app.notice("This session takes it from its next request.");
                        }
                        Err(e) => app.error_report(&e),
                    },
                    Err(e) => app.error_report(&e),
                }
            } else if !session.config().models.contains_key(&alias) {
                let first = session
                    .config()
                    .models
                    .iter()
                    .find(|(name, model)| {
                        model.provider == added.provider
                            && session.config().model_allowed(name)
                            && !session.config().missing_key(Some(name))
                    })
                    .map(|(name, _)| name.clone());
                if let Some(first) = first {
                    match session.config().resolve(Some(&first)).and_then(Client::new) {
                        Ok(client) => match agent.switch_model(client) {
                            Ok(()) => {
                                app.show_model(agent, session.config());
                                app.notice(&provider_switch_notice(&alias, &first));
                            }
                            Err(e) => app.error_report(&e),
                        },
                        Err(e) => app.error_report(&e),
                    }
                }
            }
        }
    }
}

pub(in crate::tui) fn provider_switch_notice(alias: &str, first: &str) -> String {
    if alias.is_empty() {
        format!("Now on `{first}`; /model picks another.")
    } else {
        format!("`{alias}` is no longer served; switched to `{first}`.")
    }
}
