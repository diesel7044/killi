use std::collections::BTreeSet;

use super::*;

use crate::config::{Config, RouteEntry};

use menu::refresh_public_notes;

#[derive(Clone)]
pub(super) struct RouteFlow {
    pub(super) name: Option<String>,
    pub(super) purpose: String,
    pub(super) models: Vec<String>,
    pub(super) spare: Vec<String>,
    pub(super) effort: Option<String>,
    pub(super) off: bool,
    pub(super) provider: Option<String>,
    pub(super) ticked: BTreeSet<String>,
    pub(super) fallbacks: BTreeSet<String>,
    pub(super) picking_fallbacks: bool,
    pub(super) ask: RouteAsk,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RouteAsk {
    Name,
    Purpose,
    Remove,
}

impl RouteFlow {
    fn of(name: &str, entry: &RouteEntry) -> RouteFlow {
        RouteFlow {
            name: Some(name.to_string()),
            purpose: entry.purpose.clone(),
            models: entry.models.clone(),
            spare: entry.spare.clone(),
            effort: entry.effort.clone(),
            off: entry.off,
            provider: None,
            ticked: entry.models.iter().cloned().collect(),
            fallbacks: entry.spare.iter().cloned().collect(),
            picking_fallbacks: false,
            ask: RouteAsk::Name,
        }
    }

    fn new() -> RouteFlow {
        RouteFlow {
            name: None,
            purpose: String::new(),
            models: Vec::new(),
            spare: Vec::new(),
            effort: None,
            off: false,
            provider: None,
            ticked: BTreeSet::new(),
            fallbacks: BTreeSet::new(),
            picking_fallbacks: false,
            ask: RouteAsk::Name,
        }
    }

    fn entry(&self) -> RouteEntry {
        RouteEntry {
            purpose: self.purpose.clone(),
            models: self.models.clone(),
            spare: self.spare.clone(),
            effort: self.effort.clone(),
            off: self.off,
        }
    }
}

fn old_routes(config: &Config) -> Vec<(String, RouteEntry)> {
    config
        .delegation
        .agents
        .iter()
        .filter_map(|(name, kind)| {
            let models = kind
                .models
                .clone()
                .or_else(|| kind.model.as_ref().map(|alias| vec![alias.clone()]))?;
            if models.is_empty() {
                return None;
            }
            let effort = kind
                .effort
                .as_deref()
                .filter(|e| *e != "inherit")
                .map(str::to_string);
            Some((
                name.clone(),
                RouteEntry {
                    purpose: kind.description.clone().unwrap_or_default(),
                    models,
                    spare: Vec::new(),
                    effort,
                    off: kind.enabled == Some(false),
                },
            ))
        })
        .collect()
}

fn route_note(config: &Config) -> String {
    let list: Vec<String> = config
        .routes
        .iter()
        .filter(|(_, entry)| !entry.off)
        .map(|(name, entry)| {
            let purpose = if entry.purpose.is_empty() {
                "no purpose set".to_string()
            } else {
                one_line(&entry.purpose)
            };
            format!("{name} - {purpose}")
        })
        .collect();
    if list.is_empty() {
        "There are no routes now: do the work yourself, or recreate them with /route.".to_string()
    } else {
        format!(
            "Routes were changed in config: {}. Use these names and purposes when choosing a route for the next worker.",
            list.join("; ")
        )
    }
}

fn one_line(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() > 160 {
        line.chars().take(157).collect::<String>() + "..."
    } else {
        line
    }
}

fn model_note(config: &Config, alias: &str) -> String {
    let mut parts = Vec::new();
    if config.models.get(alias).is_some_and(|m| m.public_only) {
        parts.push("public only".to_string());
    }
    if let Some(rest) = config.resting(alias) {
        parts.push(format!("resting until {}", rest.label()));
    }
    parts.join(" · ")
}

impl App {
    pub(super) fn route_local(&mut self, arg: &str) -> bool {
        let config = match Config::load() {
            Ok(config) => config,
            Err(e) => {
                self.error_report(&e);
                return true;
            }
        };
        let arg = arg.trim();
        if arg.is_empty() {
            self.routes = None;
            self.open_route_list(&config);
        } else if let Some(entry) = config.routes.get(arg) {
            self.routes = Some(RouteFlow::of(arg, entry));
            let edit = self.route_edit_picker(arg, entry);
            self.picker = Some(edit);
        } else {
            self.error(&format!("Unknown route `{arg}`; /route lists them."));
        }
        true
    }

    pub(super) fn take_route_note(&mut self) -> Option<String> {
        self.route_note.take()
    }

    pub(super) fn refresh_delegation_config(&self) {
        let Some(delegation) = &self.delegation else {
            return;
        };
        if let Ok(config) = Config::load() {
            delegation.set_config(config);
        }
    }

    pub(super) fn route_question_dismissed(&mut self) {
        let Some(flow) = self.routes.take() else {
            return;
        };
        self.commit(format!("{DIM}  (dismissed){RESET}"));
        let Ok(config) = Config::load() else {
            return;
        };
        match flow.ask {
            RouteAsk::Name => self.open_route_list(&config),
            RouteAsk::Purpose | RouteAsk::Remove => {
                let Some(name) = flow.name.as_deref() else {
                    return self.open_route_list(&config);
                };
                let Some(entry) = config.routes.get(name) else {
                    return self.open_route_list(&config);
                };
                self.routes = Some(RouteFlow::of(name, entry));
                let edit = self.route_edit_picker(name, entry);
                self.picker = Some(edit);
            }
        }
    }

    pub(super) fn route_answer(&mut self, answer: &str) {
        let Some(mut flow) = self.routes.take() else {
            return self.search_answer(answer, false);
        };
        let answer = answer.trim();
        self.commit(format!("  {FIN}->{RESET} {}", text::sanitize(answer)));
        let path = crate::config::killi_home().join("config.toml");
        match flow.ask {
            RouteAsk::Name => {
                if !crate::config::valid_route_name(answer) {
                    self.error("Use lower case letters, digits and dashes, up to 40 characters (such as web-search or code).");
                    self.routes = Some(flow);
                    return self.route_ask_name();
                }
                let config = match Config::load() {
                    Ok(config) => config,
                    Err(e) => return self.error_report(&e),
                };
                if config.routes.contains_key(answer) {
                    self.error(&format!(
                        "Route `{answer}` already exists; pick another name."
                    ));
                    self.routes = Some(flow);
                    return self.route_ask_name();
                }
                flow.name = Some(answer.to_string());
                self.routes = Some(flow);
                self.route_ask_purpose();
            }
            RouteAsk::Purpose => {
                if answer.is_empty() {
                    self.error("Write one line about what the route is for; the main model reads it when it chooses.");
                    self.routes = Some(flow);
                    return self.route_ask_purpose();
                }
                let purpose = answer.split_whitespace().collect::<Vec<_>>().join(" ");
                flow.purpose = purpose;
                let name = flow.name.clone();
                let config = match Config::load() {
                    Ok(config) => config,
                    Err(e) => {
                        self.routes = Some(flow);
                        return self.error_report(&e);
                    }
                };
                let existing = name.as_deref().and_then(|n| config.routes.get(n).cloned());
                if let (Some(name), Some(mut entry)) = (name, existing) {
                    entry.purpose = flow.purpose.clone();
                    match crate::config::set_route(&path, &name, &entry) {
                        Ok(()) => {
                            self.refresh_delegation_config();
                            let config = Config::load().unwrap_or(config);
                            self.route_note = Some(route_note(&config));
                            self.notice(&format!("Purpose saved for `{name}`."));
                            self.routes = Some(RouteFlow::of(&name, &entry));
                            let edit = self.route_edit_picker(&name, &entry);
                            self.picker = Some(edit);
                        }
                        Err(e) => {
                            self.routes = Some(flow);
                            self.error_from("/route", &e);
                        }
                    }
                } else {
                    self.routes = Some(flow);
                    self.route_announce_purpose();
                    self.open_route_providers(&config);
                }
            }
            RouteAsk::Remove => {
                let Some(name) = flow.name.clone() else {
                    return;
                };
                if answer.eq_ignore_ascii_case("yes, remove") || answer.eq_ignore_ascii_case("yes")
                {
                    match crate::config::remove_route(&path, &name) {
                        Ok(()) => {
                            self.notice(&format!("Route `{name}` removed."));
                            self.refresh_delegation_config();
                            if let Ok(config) = Config::load() {
                                self.route_note = Some(route_note(&config));
                                self.open_route_list(&config);
                            }
                        }
                        Err(e) => {
                            self.error_from("/route", &e);
                            self.routes = Some(flow);
                            self.open_route_edit_or_list(&name);
                        }
                    }
                } else {
                    self.notice(&format!("Kept route `{name}`."));
                    self.routes = Some(flow);
                    self.open_route_edit_or_list(&name);
                }
            }
        }
    }

    pub(super) fn route_choice(&mut self, choice: &PickerChoice) -> bool {
        let path = crate::config::killi_home().join("config.toml");
        match choice {
            PickerChoice::Route(name) => {
                if let Ok(config) = Config::load()
                    && let Some(entry) = config.routes.get(name)
                {
                    self.routes = Some(RouteFlow::of(name, entry));
                    let edit = self.route_edit_picker(name, entry);
                    if let Some(picker) = self.picker.as_mut() {
                        picker.push(edit);
                    } else {
                        self.picker = Some(edit);
                    }
                }
                true
            }
            PickerChoice::RouteNew => {
                self.picker = None;
                self.routes = Some(RouteFlow::new());
                self.route_ask_name();
                true
            }
            PickerChoice::RouteImport => {
                let Ok(config) = Config::load() else {
                    return true;
                };
                let old = old_routes(&config);
                let mut added = 0;
                for (name, entry) in old {
                    if config.routes.contains_key(&name) || !crate::config::valid_route_name(&name)
                    {
                        continue;
                    }
                    if crate::config::set_route(&path, &name, &entry).is_ok() {
                        added += 1;
                    }
                }
                self.refresh_delegation_config();
                self.notice(&format!(
                    "Imported {added} old route{}; the old lines stay in the config untouched.",
                    if added == 1 { "" } else { "s" }
                ));
                if let Ok(config) = Config::load() {
                    self.route_note = Some(route_note(&config));
                    self.open_route_list(&config);
                }
                true
            }
            PickerChoice::RouteEdit(name, action) => {
                let Ok(config) = Config::load() else {
                    return true;
                };
                let Some(entry) = config.routes.get(name).cloned() else {
                    self.open_route_list(&config);
                    return true;
                };
                self.routes = Some(RouteFlow::of(name, &entry));
                match *action {
                    "purpose" => self.route_ask_purpose(),
                    "models" => self.open_route_providers(&config),
                    "order" => self.open_route_order(name, &entry.models),
                    "fallbacks" => {
                        if let Some(flow) = self.routes.as_mut() {
                            flow.picking_fallbacks = true;
                        }
                        self.open_route_providers(&config);
                    }
                    "effort" => self.open_route_effort(name),
                    "switch" => {
                        let mut next = entry.clone();
                        next.off = !next.off;
                        match crate::config::set_route(&path, name, &next) {
                            Ok(()) => {
                                self.refresh_delegation_config();
                                let config = Config::load().unwrap_or(config);
                                self.route_note = Some(route_note(&config));
                                self.notice(&format!(
                                    "Route `{name}` is {} here and in every new session.",
                                    if next.off { "off" } else { "on" }
                                ));
                            }
                            Err(e) => self.error_from("/route", &e),
                        }
                        self.routes = Some(RouteFlow::of(name, &next));
                        let options = self.route_edit_options(name, &next);
                        if let Some(picker) = self.picker.as_mut() {
                            picker.refresh(options);
                        }
                    }
                    "remove" => {
                        self.routes = Some(RouteFlow::of(name, &entry));
                        self.route_ask_remove(name);
                    }
                    _ => {}
                }
                true
            }
            PickerChoice::RouteStep(step) => {
                let Ok(config) = Config::load() else {
                    return true;
                };
                match *step {
                    "save" => self.route_save_models(&config),
                    "toggle" => {
                        if let Some(flow) = self.routes.as_mut() {
                            flow.picking_fallbacks = !flow.picking_fallbacks;
                        }
                        let options = self.route_provider_options(&config);
                        if let Some(picker) = self.picker.as_mut() {
                            picker.refresh(options);
                        }
                    }
                    _ => {}
                }
                true
            }
            PickerChoice::RouteProvider(provider) => {
                self.open_route_provider_models(provider);
                true
            }
            PickerChoice::RouteEffort(name, effort) => {
                let path = crate::config::killi_home().join("config.toml");
                let Ok(config) = Config::load() else {
                    return true;
                };
                let Some(mut entry) = config.routes.get(name).cloned() else {
                    return true;
                };
                entry.effort = effort.clone();
                match crate::config::set_route(&path, name, &entry) {
                    Ok(()) => {
                        self.refresh_delegation_config();
                        let config = Config::load().unwrap_or(config);
                        self.route_note = Some(route_note(&config));
                        self.notice(&format!(
                            "Route `{name}` uses {}.",
                            effort
                                .clone()
                                .unwrap_or_else(|| "each model's own thinking level".into())
                        ));
                        self.routes = Some(RouteFlow::of(name, &entry));
                        self.route_pop_and_refresh_edit(name, &entry);
                    }
                    Err(e) => self.error_from("/route", &e),
                }
                true
            }
            PickerChoice::RouteOrder(name, index, up) => {
                self.route_move_model(name, *index, *up);
                true
            }
            _ => false,
        }
    }

    pub(super) fn route_models_chosen(&mut self, picker: &mut Picker, _ticked: Vec<String>) {
        self.route_sync_ticks(picker);
        picker.pop();
        self.route_refresh_after_pop(picker);
    }

    pub(super) fn route_refresh_after_pop(&mut self, picker: &mut Picker) {
        if self.routes.is_none() {
            return;
        }
        if picker.title == "Route providers"
            && let Ok(config) = Config::load()
        {
            let options = self.route_provider_options(&config);
            picker.refresh(options);
        }
    }

    pub(super) fn route_sync_ticks(&mut self, picker: &Picker) {
        let Some(kind) = picker.multi.as_ref() else {
            return;
        };
        let target_is_fallbacks = match kind {
            MultiFor::RouteFallbacks => true,
            MultiFor::RouteModels => false,
            MultiFor::CustomModels => return,
        };
        let Some(flow) = self.routes.as_mut() else {
            return;
        };
        let Some(provider) = flow.provider.clone() else {
            return;
        };
        let Ok(config) = Config::load() else {
            return;
        };
        let aliases: BTreeSet<String> = config
            .models
            .iter()
            .filter(|(alias, model)| model.provider == *provider && config.model_allowed(alias))
            .map(|(alias, _)| alias.clone())
            .collect();
        let target = if target_is_fallbacks {
            &mut flow.fallbacks
        } else {
            &mut flow.ticked
        };
        target.retain(|alias| !aliases.contains(alias));
        for &i in &picker.ticked {
            if let Some((alias, _, _)) = picker.options.get(i) {
                target.insert(alias.clone());
            }
        }
    }

    pub(super) fn route_toggle_public(&mut self, alias: &str) {
        let path = crate::config::killi_home().join("config.toml");
        let Ok(config) = Config::load() else {
            return;
        };
        let Some(model) = config.models.get(alias) else {
            return;
        };
        let next = !model.public_only;
        match crate::config::set_model_public_only(&path, alias, next) {
            Ok(()) => {
                self.refresh_delegation_config();
                self.notice(&format!(
                    "`{alias}` is {} from the next worker: private data {} go there.",
                    if next {
                        "public only"
                    } else {
                        "no longer public only"
                    },
                    if next { "will not" } else { "may" }
                ));
                self.route_note = Some(format!(
                    "Model `{alias}` is now {}. Private tasks must not use it.",
                    if next {
                        "public only"
                    } else {
                        "allowed for private data"
                    }
                ));
                if let Ok(config) = Config::load()
                    && let Some(picker) = self.picker.as_mut()
                {
                    refresh_public_notes(picker, &config);
                    for parent in &mut picker.parents {
                        refresh_public_notes(parent, &config);
                    }
                }
            }
            Err(e) => self.error_from("/route", &e),
        }
    }
}

mod flow;
mod menu;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_routes_come_from_delegation_agents_with_models() {
        let config: Config = toml::from_str(
            "[delegation.agents.web]\ndescription = \"research with URLs\"\nmodels = [\"p/a\"]\n\n\
             [delegation.agents.code]\nmodel = \"p/b\"\nenabled = false\n\n\
             [delegation.agents.empty]\ndescription = \"no models\"\n",
        )
        .unwrap();
        let old = old_routes(&config);
        assert_eq!(old.len(), 2);
        assert_eq!(old[0].0, "code");
        assert_eq!(old[0].1.models, vec!["p/b"]);
        assert!(old[0].1.off);
        assert_eq!(old[1].0, "web");
        assert_eq!(old[1].1.purpose, "research with URLs");
        assert_eq!(old[1].1.models, vec!["p/a"]);
    }

    #[test]
    fn route_note_names_purposes_and_skips_off_routes() {
        let config: Config = toml::from_str(
            "[routes.code]\npurpose = \"write and check code\"\nmodels = [\"p/a\"]\n\n\
             [routes.old]\npurpose = \"retired\"\nmodels = [\"p/b\"]\noff = true\n",
        )
        .unwrap();
        let note = route_note(&config);
        assert!(note.contains("code - write and check code"), "{note}");
        assert!(!note.contains("retired"), "{note}");
    }

    #[test]
    fn public_only_mark_shows_in_model_labels() {
        let config: Config = toml::from_str(
            "[models.\"p/a\"]\nprovider = \"p\"\nmodel = \"a\"\npublic_only = true\n",
        )
        .unwrap();
        assert_eq!(model_note(&config, "p/a"), "public only");
        assert_eq!(model_note(&config, "p/b"), "");
    }
}
