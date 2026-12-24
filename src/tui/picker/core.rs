use super::super::*;

pub(in crate::tui) struct Picker {
    pub(in crate::tui) title: String,

    pub(in crate::tui) options: Vec<(String, String, PickerChoice)>,

    pub(in crate::tui) query: String,

    pub(in crate::tui) shown: Vec<usize>,

    pub(in crate::tui) selected: usize,
    pub(in crate::tui) multi: Option<MultiFor>,
    pub(in crate::tui) ticked: std::collections::BTreeSet<usize>,
    pub(in crate::tui) parents: Vec<Picker>,
    pub(in crate::tui) back: bool,
    pub(in crate::tui) public_toggle: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(in crate::tui) enum MultiFor {
    CustomModels,
    RouteModels,
    RouteFallbacks,
}

impl Picker {
    pub(in crate::tui) fn new(
        title: String,
        options: Vec<(String, String, PickerChoice)>,
        selected: usize,
    ) -> Picker {
        let shown = (0..options.len()).collect();
        Picker {
            title,
            options,
            query: String::new(),
            shown,
            selected,
            multi: None,
            ticked: std::collections::BTreeSet::new(),
            parents: Vec::new(),
            back: false,
            public_toggle: false,
        }
    }

    pub(in crate::tui) fn is_multi(&self) -> bool {
        self.multi.is_some()
    }

    pub(in crate::tui) fn push(&mut self, child: Picker) {
        let mut child = child;
        child.back = true;
        let parent = std::mem::replace(self, child);
        self.parents.push(parent);
    }

    pub(in crate::tui) fn pop(&mut self) -> bool {
        if let Some(parent) = self.parents.pop() {
            *self = parent;
            true
        } else {
            false
        }
    }

    pub(in crate::tui) fn refresh(&mut self, options: Vec<(String, String, PickerChoice)>) {
        let ticked: std::collections::BTreeSet<String> = self
            .ticked
            .iter()
            .filter_map(|&i| self.options.get(i).map(|o| o.0.clone()))
            .collect();
        let query = self.query.clone();
        let selected = self.selected;
        self.options = options;
        self.ticked = self
            .options
            .iter()
            .enumerate()
            .filter(|(_, o)| ticked.contains(&o.0))
            .map(|(i, _)| i)
            .collect();
        self.filter(query);
        if self.shown.is_empty() {
            self.selected = 0;
        } else {
            self.selected = selected.min(self.shown.len() - 1);
        }
    }

    pub(in crate::tui) fn filter(&mut self, query: String) {
        let all: Vec<usize> = (0..self.options.len()).collect();
        self.shown = menu::fuzzy_filter(&all, &query, |&i| &self.options[i].0);
        self.query = query;
        self.selected = 0;
    }

    pub(in crate::tui) fn choice(&self) -> Option<&PickerChoice> {
        self.shown.get(self.selected).map(|&i| &self.options[i].2)
    }

    pub(in crate::tui) fn preview_theme(&self) {
        if let Some(PickerChoice::Theme(name)) = self.choice() {
            text::set_theme(name);
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(in crate::tui) enum ModelPick {
    Session,
    Backup,
    Advisor,
}

#[derive(Clone)]
pub(in crate::tui) enum PickerChoice {
    Session(PathBuf),
    Model(String),
    BackupModel(String),
    Advisor(String),
    Effort(String),
    Theme(String),
    Mcp(String),
    Prune(usize),
    Search(String),
    Image(String),
    Provider(String),
    ProviderMenu(String),
    KeysMenu(String),
    ProviderAddKey(String),
    KeyMenu(String, usize),
    KeyAction(String, usize, &'static str),
    PairModel(Role, String),
    PairEffort(Role, String),
    Update(bool),
    Mode(Mode),
    Verbosity(Verbosity),

    Quit(bool),
    Back,
    Route(String),
    RouteNew,
    RouteImport,
    RouteEdit(String, &'static str),
    RouteStep(&'static str),
    RouteProvider(String),
    RouteEffort(String, Option<String>),
    RouteOrder(String, usize, bool),
    Stay,
}

impl App {
    fn provider_choice(&mut self, choice: &PickerChoice) -> bool {
        match choice {
            PickerChoice::ProviderMenu(name) => self.open_provider_menu(name),
            PickerChoice::KeysMenu(name) => self.open_keys_menu(name),
            PickerChoice::KeyMenu(name, index) => self.open_key_menu(name, *index),
            PickerChoice::ProviderAddKey(name) => self.begin_key_add(name),
            PickerChoice::KeyAction(name, index, action) => {
                if *action == "rename" {
                    self.begin_key_rename(name, *index);
                } else {
                    self.next_input =
                        Some(Input::ProviderKeyAction(name.clone(), *index, action, None));
                }
            }
            _ => return false,
        }
        true
    }

    pub(in crate::tui) fn on_key_picker(&mut self, key: KeyEvent) -> Idle {
        let mut follow = false;
        let mut public_toggle = None;
        let picker = self.picker.as_mut().expect("picker is open");
        match key.code {
            KeyCode::Up => {
                picker.selected = picker.selected.saturating_sub(1);
                if self.theme_before_preview.is_some() {
                    picker.preview_theme();
                    follow = true;
                }
            }
            KeyCode::Down => {
                picker.selected = (picker.selected + 1).min(picker.shown.len().saturating_sub(1));
                if self.theme_before_preview.is_some() {
                    picker.preview_theme();
                    follow = true;
                }
            }
            KeyCode::Esc => {
                let mut picker = self.picker.take().expect("picker is open");
                self.route_sync_ticks(&picker);
                if picker.pop() {
                    self.route_refresh_after_pop(&mut picker);
                    self.picker = Some(picker);
                    return Idle::Continue;
                }
                self.update_dismissed();
                self.custom_cancelled();
                self.image = None;
                self.routes = None;
                if let Some(before) = self.theme_before_preview.take() {
                    text::set_theme(&before);
                    follow = true;
                }
            }
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                let mut picker = self.picker.take().expect("picker is open");
                self.route_sync_ticks(&picker);
                if picker.pop() {
                    self.route_refresh_after_pop(&mut picker);
                    self.picker = Some(picker);
                    return Idle::Continue;
                }
                self.update_dismissed();
                self.custom_cancelled();
                self.image = None;
                self.routes = None;
                if let Some(before) = self.theme_before_preview.take() {
                    text::set_theme(&before);
                    follow = true;
                }
            }
            KeyCode::Backspace => {
                let mut query = picker.query.clone();
                query.pop();
                picker.filter(query);
                if self.theme_before_preview.is_some() {
                    picker.preview_theme();
                    follow = true;
                }
            }
            KeyCode::Char(' ') if picker.is_multi() => {
                if let Some(&i) = picker.shown.get(picker.selected)
                    && !picker.ticked.insert(i)
                {
                    picker.ticked.remove(&i);
                }
            }
            KeyCode::Char('P')
                if picker.public_toggle
                    && !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                if let Some(&i) = picker.shown.get(picker.selected)
                    && let Some((alias, _, _)) = picker.options.get(i)
                {
                    public_toggle = Some(alias.clone());
                }
            }
            KeyCode::Enter | KeyCode::Tab if picker.is_multi() => {
                let purpose = picker.multi.clone().expect("a multi picker has a purpose");
                let mut ticked = Vec::new();
                for i in 0..picker.options.len() {
                    if !picker.ticked.contains(&i) {
                        continue;
                    }
                    let value = match &purpose {
                        MultiFor::CustomModels
                        | MultiFor::RouteModels
                        | MultiFor::RouteFallbacks => picker.options[i].0.clone(),
                    };
                    ticked.push(value);
                }
                if ticked.is_empty() && purpose == MultiFor::CustomModels {
                    self.notice("Tick the models to add with Space; Enter saves them.");
                    return Idle::Continue;
                }
                return match purpose {
                    MultiFor::CustomModels => {
                        self.picker = None;
                        let Some(flow) = self.custom.take() else {
                            return Idle::Continue;
                        };
                        Idle::Input(Input::CustomProvider(flow, ticked))
                    }
                    MultiFor::RouteModels | MultiFor::RouteFallbacks => {
                        let mut picker = self.picker.take().expect("picker was open");
                        self.route_models_chosen(&mut picker, ticked);
                        self.picker = Some(picker);
                        Idle::Continue
                    }
                };
            }
            KeyCode::Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                let query = format!("{}{c}", picker.query);
                picker.filter(query);
                if self.theme_before_preview.is_some() {
                    picker.preview_theme();
                    follow = true;
                }
            }
            KeyCode::Enter | KeyCode::Tab => {
                if let Some(choice) = picker.choice().cloned() {
                    if let PickerChoice::Session(path) = &choice
                        && crate::session::is_locked(path)
                    {
                        self.notice(
                            "that session is still running; continue it there, or start /new",
                        );
                        return Idle::Continue;
                    }
                    if matches!(choice, PickerChoice::Back) {
                        let mut picker = self.picker.take().expect("picker is open");
                        self.route_sync_ticks(&picker);
                        if picker.pop() {
                            self.route_refresh_after_pop(&mut picker);
                            self.picker = Some(picker);
                        } else {
                            self.routes = None;
                        }
                        return Idle::Continue;
                    }
                    if self.route_choice(&choice) {
                        return Idle::Continue;
                    }
                    if self.provider_choice(&choice) {
                        return Idle::Continue;
                    }
                    self.picker = None;
                    return match choice {
                        PickerChoice::Session(path) => Idle::Input(Input::Resume(path)),
                        PickerChoice::Model(alias) => Idle::Input(Input::Model(alias)),
                        PickerChoice::BackupModel(alias) => Idle::Input(Input::BackupModel(alias)),
                        PickerChoice::Advisor(alias) => Idle::Input(Input::Advisor(alias)),
                        PickerChoice::Effort(effort) => Idle::Input(Input::Effort(effort)),
                        PickerChoice::Theme(name) => Idle::Input(Input::Theme(name)),
                        PickerChoice::Mcp(name) => Idle::Input(Input::Mcp(name, true)),
                        PickerChoice::Prune(keep) => Idle::Input(Input::Prune(keep)),
                        PickerChoice::Search(provider) => {
                            self.search_pick(&provider);
                            Idle::Continue
                        }
                        PickerChoice::Image(preset) => {
                            self.image_pick(&preset);
                            Idle::Continue
                        }
                        PickerChoice::Provider(preset) => {
                            self.provider_pick(&preset);
                            Idle::Continue
                        }
                        PickerChoice::Update(install) => {
                            self.on_update_choice(install);
                            Idle::Continue
                        }
                        PickerChoice::Mode(mode) => {
                            self.set_mode(mode.name());
                            Idle::Continue
                        }
                        PickerChoice::Verbosity(verbosity) => {
                            self.set_verbosity(verbosity.name());
                            Idle::Continue
                        }
                        PickerChoice::Quit(pause) => Idle::Input(Input::Quit(pause)),
                        PickerChoice::PairModel(role, alias) => {
                            Idle::Input(Input::PairModel(role, alias))
                        }
                        PickerChoice::PairEffort(role, effort) => {
                            Idle::Input(Input::PairEffort(role, effort))
                        }
                        PickerChoice::Stay
                        | PickerChoice::Back
                        | PickerChoice::Route(_)
                        | PickerChoice::RouteNew
                        | PickerChoice::RouteImport
                        | PickerChoice::RouteEdit(_, _)
                        | PickerChoice::RouteStep(_)
                        | PickerChoice::RouteProvider(_)
                        | PickerChoice::RouteEffort(_, _)
                        | PickerChoice::RouteOrder(_, _, _)
                        | PickerChoice::ProviderMenu(_)
                        | PickerChoice::KeysMenu(_)
                        | PickerChoice::ProviderAddKey(_)
                        | PickerChoice::KeyMenu(_, _)
                        | PickerChoice::KeyAction(_, _, _) => Idle::Continue,
                    };
                }
            }
            _ => {}
        }
        if let Some(alias) = public_toggle {
            self.route_toggle_public(&alias);
        }
        if follow {
            self.repaint_banner();
        }
        Idle::Continue
    }

    pub(in crate::tui) fn picker_key_while_busy(&mut self, key: KeyEvent) -> bool {
        if self.picker.is_none() {
            return false;
        }
        if let Idle::Input(input) = self.on_key_picker(key) {
            self.next_input = Some(input);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pushed_picker_returns_to_its_parent_with_back() {
        let mut picker = Picker::new(
            "Top".into(),
            vec![("a".into(), String::new(), PickerChoice::Stay)],
            0,
        );
        picker.push(Picker::new(
            "Child".into(),
            vec![("b".into(), String::new(), PickerChoice::Stay)],
            0,
        ));
        assert_eq!(picker.title, "Child");
        assert!(picker.back);
        assert_eq!(picker.parents.len(), 1);
        assert!(picker.pop());
        assert_eq!(picker.title, "Top");
        assert!(!picker.back);
        assert!(!picker.pop());
    }

    #[test]
    fn refresh_keeps_ticked_rows_by_name() {
        let mut picker = Picker::new(
            "Models".into(),
            vec![
                ("p/a".into(), String::new(), PickerChoice::Stay),
                ("p/b".into(), String::new(), PickerChoice::Stay),
            ],
            0,
        );
        picker.multi = Some(MultiFor::RouteModels);
        picker.ticked.insert(1);
        picker.refresh(vec![
            ("p/b".into(), "public only".into(), PickerChoice::Stay),
            ("p/a".into(), String::new(), PickerChoice::Stay),
        ]);
        assert_eq!(picker.options[0].1, "public only");
        assert_eq!(picker.ticked.len(), 1);
        let ticked = *picker.ticked.iter().next().unwrap();
        assert_eq!(picker.options[ticked].0, "p/b");
    }
}
