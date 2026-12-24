use super::*;

impl App {
    pub(super) fn open_route_provider_models(&mut self, provider: &str) {
        let Ok(config) = Config::load() else {
            return;
        };
        let fallbacks = self.routes.as_ref().is_some_and(|f| f.picking_fallbacks);
        if let Some(flow) = self.routes.as_mut() {
            flow.provider = Some(provider.to_string());
        }
        let ticked = self
            .routes
            .as_ref()
            .map(|f| {
                if fallbacks {
                    f.fallbacks.clone()
                } else {
                    f.ticked.clone()
                }
            })
            .unwrap_or_default();
        let mut options: Vec<(String, String, PickerChoice)> = config
            .models
            .iter()
            .filter(|(alias, model)| model.provider == provider && config.model_allowed(alias))
            .map(|(alias, _)| {
                (
                    alias.clone(),
                    model_note(&config, alias),
                    PickerChoice::Stay,
                )
            })
            .collect();
        options.sort_by(|a, b| a.0.cmp(&b.0));
        let selected = options
            .iter()
            .position(|(alias, _, _)| ticked.contains(alias))
            .unwrap_or(0);
        let title = if fallbacks {
            format!("{provider} fallbacks")
        } else {
            format!("{provider} models")
        };
        let mut picker = Picker::new(title, options, selected);
        picker.multi = Some(if fallbacks {
            MultiFor::RouteFallbacks
        } else {
            MultiFor::RouteModels
        });
        picker.public_toggle = true;
        for (i, (alias, _, _)) in picker.options.iter().enumerate() {
            if ticked.contains(alias) {
                picker.ticked.insert(i);
            }
        }
        if let Some(top) = self.picker.as_mut() {
            top.push(picker);
        } else {
            self.picker = Some(picker);
        }
    }

    pub(in crate::tui) fn ordered_models(&self, config: &Config) -> Vec<String> {
        let Some(flow) = self.routes.as_ref() else {
            return Vec::new();
        };
        let known = |alias: &str| {
            let (base, _) = crate::config::split_key_suffix(alias);
            config.models.contains_key(base) || config.models.contains_key(alias)
        };
        let mut models: Vec<String> = flow
            .models
            .iter()
            .filter(|alias| flow.ticked.contains(*alias) && known(alias))
            .cloned()
            .collect();
        for alias in &flow.ticked {
            if known(alias) && !models.contains(alias) {
                models.push(alias.clone());
            }
        }
        models
    }

    pub(in crate::tui) fn ordered_fallbacks(&self, config: &Config) -> Vec<String> {
        let Some(flow) = self.routes.as_ref() else {
            return Vec::new();
        };
        let known = |alias: &str| {
            let (base, _) = crate::config::split_key_suffix(alias);
            config.models.contains_key(base) || config.models.contains_key(alias)
        };
        let mut spares: Vec<String> = flow
            .spare
            .iter()
            .filter(|alias| flow.fallbacks.contains(*alias) && known(alias))
            .cloned()
            .collect();
        for alias in &flow.fallbacks {
            if known(alias) && !spares.contains(alias) {
                spares.push(alias.clone());
            }
        }
        spares
    }

    pub(super) fn route_save_models(&mut self, config: &Config) {
        let Some(flow) = self.routes.clone() else {
            return;
        };
        let path = crate::config::killi_home().join("config.toml");
        let Some(name) = flow.name.as_deref() else {
            self.error("Give the route a name first.");
            return;
        };
        let models = self.ordered_models(config);
        if models.is_empty() {
            self.notice("Tick at least one model with Space, then choose Save.");
            return;
        }
        let mut entry = flow.entry();
        entry.models = models;
        entry.spare = self.ordered_fallbacks(config);
        match crate::config::set_route(&path, name, &entry) {
            Ok(()) => {
                let fallbacks = if entry.spare.is_empty() {
                    String::new()
                } else {
                    format!(", then {}", entry.spare.join(", "))
                };
                self.notice(&format!(
                    "Route `{name}` saved with {} model{}{fallbacks}: {}.",
                    entry.models.len(),
                    if entry.models.len() == 1 { "" } else { "s" },
                    entry.models.join(", ")
                ));
                self.refresh_delegation_config();
                if let Ok(config) = Config::load() {
                    self.route_note = Some(route_note(&config));
                    self.open_route_list(&config);
                }
                self.routes = None;
            }
            Err(e) => self.error_from("/route", &e),
        }
    }

    pub(super) fn open_route_effort(&mut self, name: &str) {
        let mut options = vec![(
            "Each model's own".into(),
            "no route thinking level".into(),
            PickerChoice::RouteEffort(name.to_string(), None),
        )];
        for level in crate::config::local_ladder() {
            let note = if level.label.is_empty() {
                level.id.clone()
            } else {
                format!("{} - {}", level.id, level.label)
            };
            options.push((
                level.id.clone(),
                note,
                PickerChoice::RouteEffort(name.to_string(), Some(level.id)),
            ));
        }
        let picker = Picker::new("Route thinking level".into(), options, 0);
        if let Some(top) = self.picker.as_mut() {
            top.push(picker);
        } else {
            self.picker = Some(picker);
        }
    }

    pub(super) fn open_route_order(&mut self, name: &str, models: &[String]) {
        let options = self.route_order_options(name, models);
        let picker = Picker::new("Order route models".into(), options, 0);
        if let Some(top) = self.picker.as_mut() {
            top.push(picker);
        } else {
            self.picker = Some(picker);
        }
    }

    pub(super) fn route_move_model(&mut self, name: &str, index: usize, up: bool) {
        let path = crate::config::killi_home().join("config.toml");
        let Ok(config) = Config::load() else {
            return;
        };
        let Some(mut entry) = config.routes.get(name).cloned() else {
            return;
        };
        let to = if up {
            index.checked_sub(1)
        } else {
            (index + 1 < entry.models.len()).then_some(index + 1)
        };
        let Some(to) = to else {
            return;
        };
        entry.models.swap(index, to);
        match crate::config::set_route(&path, name, &entry) {
            Ok(()) => {
                self.refresh_delegation_config();
                let config = Config::load().unwrap_or(config);
                self.route_note = Some(route_note(&config));
                self.routes = Some(RouteFlow::of(name, &entry));
                let options = self.route_order_options(name, &entry.models);
                if let Some(picker) = self.picker.as_mut() {
                    picker.refresh(options);
                }
            }
            Err(e) => self.error_from("/route", &e),
        }
    }

    fn route_order_options(
        &self,
        name: &str,
        models: &[String],
    ) -> Vec<(String, String, PickerChoice)> {
        let mut options = Vec::new();
        for (i, alias) in models.iter().enumerate() {
            if i > 0 {
                options.push((
                    format!("up {alias}"),
                    "move up".into(),
                    PickerChoice::RouteOrder(name.to_string(), i, true),
                ));
            }
            if i + 1 < models.len() {
                options.push((
                    format!("down {alias}"),
                    "move down".into(),
                    PickerChoice::RouteOrder(name.to_string(), i, false),
                ));
            }
        }
        options.push(("Back".into(), String::new(), PickerChoice::Back));
        options
    }
}
