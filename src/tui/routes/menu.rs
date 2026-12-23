use super::*;

pub(super) fn refresh_public_notes(picker: &mut Picker, config: &Config) {
    let options = picker
        .options
        .iter()
        .map(|(name, _, choice)| {
            if config.models.contains_key(name) {
                (name.clone(), model_note(config, name), choice.clone())
            } else {
                (name.clone(), String::new(), choice.clone())
            }
        })
        .collect();
    picker.refresh(options);
}

impl App {
    pub(super) fn route_ask_name(&mut self) {
        self.search_question(
            "Route name (lower case letters, digits and dashes, for example web-search or code):",
            Vec::new(),
        );
        if let Some(flow) = self.routes.as_mut() {
            flow.ask = RouteAsk::Name;
        }
    }

    pub(super) fn route_ask_purpose(&mut self) {
        self.search_question(
            "What is this route for? One line: the main model reads it when it chooses a route.",
            Vec::new(),
        );
        if let Some(flow) = self.routes.as_mut() {
            flow.ask = RouteAsk::Purpose;
        }
    }

    pub(super) fn route_announce_purpose(&mut self) {
        self.begin(Kind::Note);
        self.commit(format!(
            "{DIM}This line is what the main model reads when it chooses a route.{RESET}"
        ));
    }

    pub(super) fn route_ask_remove(&mut self, name: &str) {
        self.search_question(
            &format!("Remove route `{name}`?"),
            vec!["yes, remove".into()],
        );
        if let Some(flow) = self.routes.as_mut() {
            flow.ask = RouteAsk::Remove;
        }
    }

    pub(super) fn open_route_list(&mut self, config: &Config) {
        let old = old_routes(config)
            .into_iter()
            .filter(|(name, _)| {
                !config.routes.contains_key(name) && crate::config::valid_route_name(name)
            })
            .count();
        let mut options: Vec<(String, String, PickerChoice)> = config
            .routes
            .iter()
            .map(|(name, entry)| {
                let count = entry.models.len();
                let fallbacks = if entry.spare.is_empty() {
                    String::new()
                } else {
                    format!(" - then: {}", entry.spare.join(", "))
                };
                let note = format!(
                    "{} - {} model{}{fallbacks} - {}",
                    one_line(&entry.purpose),
                    count,
                    if count == 1 { "" } else { "s" },
                    if entry.off { "off" } else { "on" }
                );
                (name.clone(), note, PickerChoice::Route(name.clone()))
            })
            .collect();
        options.push((
            "New route".into(),
            "name, purpose, providers and models".into(),
            PickerChoice::RouteNew,
        ));
        if old > 0 {
            options.push((
                format!("Import {old} old routes"),
                "copy names, descriptions and models; the old lines stay".into(),
                PickerChoice::RouteImport,
            ));
        }
        self.picker = Some(Picker::new("Routes".into(), options, 0));
    }

    pub(super) fn open_route_edit_or_list(&mut self, name: &str) {
        if let Ok(config) = Config::load()
            && let Some(entry) = config.routes.get(name)
        {
            let edit = self.route_edit_picker(name, entry);
            self.picker = Some(edit);
        } else if let Ok(config) = Config::load() {
            self.open_route_list(&config);
        }
    }

    pub(super) fn route_edit_options(
        &self,
        name: &str,
        entry: &RouteEntry,
    ) -> Vec<(String, String, PickerChoice)> {
        let models = if entry.models.is_empty() {
            "none".to_string()
        } else {
            entry.models.join(", ")
        };
        let mut options = vec![
            (
                "Purpose".into(),
                one_line(&entry.purpose),
                PickerChoice::RouteEdit(name.to_string(), "purpose"),
            ),
            (
                "Models".into(),
                format!(
                    "{} model{} - {models}",
                    entry.models.len(),
                    if entry.models.len() == 1 { "" } else { "s" }
                ),
                PickerChoice::RouteEdit(name.to_string(), "models"),
            ),
            (
                "Fallbacks".into(),
                if entry.spare.is_empty() {
                    "none".into()
                } else {
                    format!("then: {}", entry.spare.join(", "))
                },
                PickerChoice::RouteEdit(name.to_string(), "fallbacks"),
            ),
            (
                "Thinking level".into(),
                entry
                    .effort
                    .clone()
                    .unwrap_or_else(|| "each model's own".into()),
                PickerChoice::RouteEdit(name.to_string(), "effort"),
            ),
            (
                if entry.off { "Switch on" } else { "Switch off" }.into(),
                String::new(),
                PickerChoice::RouteEdit(name.to_string(), "switch"),
            ),
            (
                "Remove".into(),
                "asks once".into(),
                PickerChoice::RouteEdit(name.to_string(), "remove"),
            ),
            ("Back".into(), String::new(), PickerChoice::Back),
        ];
        if entry.models.len() > 1 {
            options.insert(
                2,
                (
                    "Order models".into(),
                    "move a model up or down".into(),
                    PickerChoice::RouteEdit(name.to_string(), "order"),
                ),
            );
        }
        options
    }

    pub(super) fn route_edit_picker(&self, name: &str, entry: &RouteEntry) -> Picker {
        Picker::new(
            format!("Route {name}"),
            self.route_edit_options(name, entry),
            0,
        )
    }

    pub(super) fn route_pop_and_refresh_edit(&mut self, name: &str, entry: &RouteEntry) {
        let options = self.route_edit_options(name, entry);
        if let Some(picker) = self.picker.as_mut() {
            picker.pop();
            picker.refresh(options);
        }
    }

    pub(super) fn open_route_providers(&mut self, config: &Config) {
        let options = self.route_provider_options(config);
        let picker = Picker::new("Route providers".into(), options, 0);
        if let Some(top) = self.picker.as_mut() {
            top.push(picker);
        } else {
            self.picker = Some(picker);
        }
    }

    pub(super) fn route_provider_options(
        &self,
        config: &Config,
    ) -> Vec<(String, String, PickerChoice)> {
        let mut options: Vec<(String, String, PickerChoice)> = config
            .providers
            .keys()
            .map(|provider| {
                let all: Vec<&String> = config
                    .models
                    .iter()
                    .filter(|(alias, model)| {
                        model.provider == *provider && config.model_allowed(alias)
                    })
                    .map(|(alias, _)| alias)
                    .collect();
                let ticked = self
                    .routes
                    .as_ref()
                    .map(|flow| {
                        let set = if flow.picking_fallbacks {
                            &flow.fallbacks
                        } else {
                            &flow.ticked
                        };
                        all.iter().filter(|alias| set.contains(**alias)).count()
                    })
                    .unwrap_or(0);
                let note = format!("{} of {} models ticked", ticked, all.len());
                (
                    provider.clone(),
                    note,
                    PickerChoice::RouteProvider(provider.clone()),
                )
            })
            .collect();
        options.push((
            "Save".into(),
            "write this route to the config".into(),
            PickerChoice::RouteStep("save"),
        ));
        options.push((
            if self.routes.as_ref().is_some_and(|f| f.picking_fallbacks) {
                "Models".into()
            } else {
                "Fallbacks".into()
            },
            if self.routes.as_ref().is_some_and(|f| f.picking_fallbacks) {
                "tick the models tried first".into()
            } else {
                "tick the models tried after them".into()
            },
            PickerChoice::RouteStep("toggle"),
        ));
        options.push(("Back".into(), String::new(), PickerChoice::Back));
        options
    }
}
