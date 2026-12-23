use std::collections::BTreeMap;
use std::fs;

use super::*;

use crate::config::{Level, ResolvedModel};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Models,
    All,
    Work,
}

impl Tab {
    fn title(self) -> &'static str {
        match self {
            Tab::Models => "Models",
            Tab::All => "All models",
            Tab::Work => "Work",
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
enum Flow {
    Providers,
    Models(String),
    Detail(String),
}

enum Edit {
    Number(String),
    Level { query: String, selected: usize },
    Text(String),
}

struct Row {
    label: &'static str,
    value: String,
    source: &'static str,
    action: Action,
}

enum Action {
    Number {
        where_to: Where,
        key: &'static str,
        min: u64,
        max: u64,
    },
    Bool(Where, &'static str),
    Text(Where, &'static str),
    LevelPick(Vec<Level>),
}

#[derive(Clone, Copy)]
enum Where {
    Model,
    Compaction,
    Agent,
    Work,
}

pub(super) struct Settings {
    tab: Tab,
    flow: Flow,
    filter: String,
    selected: usize,
    row: usize,
    edit: Option<Edit>,
    message: Option<String>,
    config: Config,
    lines: Vec<String>,
    providers: Vec<(String, Vec<String>)>,
}

impl Settings {
    pub(super) fn new() -> Self {
        let mut out = Self {
            tab: Tab::Models,
            flow: Flow::Providers,
            filter: String::new(),
            selected: 0,
            row: 0,
            edit: None,
            message: None,
            config: Config::default(),
            lines: Vec::new(),
            providers: Vec::new(),
        };
        out.refresh();
        out
    }

    fn refresh(&mut self) {
        let path = crate::config::killi_home().join("config.toml");
        if let Ok(text) = fs::read_to_string(&path) {
            self.lines = text.lines().map(str::to_string).collect();
            if let Ok(config) = toml::from_str::<Config>(&text) {
                self.config = config;
            }
        }
        let mut by_provider: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (alias, model) in &self.config.models {
            if self.config.model_allowed(alias) {
                by_provider
                    .entry(model.provider.clone())
                    .or_default()
                    .push(alias.clone());
            }
        }
        self.providers = by_provider.into_iter().collect();
    }

    fn has_line(&self, section: &str, key: &str) -> bool {
        let text = self.lines.join("\n");
        crate::config::has_setting_in(&text, section, key)
    }

    fn shown_providers(&self) -> Vec<usize> {
        let query = self.filter.to_ascii_lowercase();
        (0..self.providers.len())
            .filter(|&i| {
                query.is_empty()
                    || self.providers[i].0.to_ascii_lowercase().contains(&query)
                    || self.providers[i]
                        .1
                        .iter()
                        .any(|alias| alias.to_ascii_lowercase().contains(&query))
            })
            .collect()
    }

    fn shown_models(&self, provider: &str) -> Vec<String> {
        let query = self.filter.to_ascii_lowercase();
        self.providers
            .iter()
            .find(|(name, _)| name == provider)
            .map(|(_, models)| {
                models
                    .iter()
                    .filter(|alias| query.is_empty() || alias.to_ascii_lowercase().contains(&query))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    fn back(&mut self) -> bool {
        self.edit = None;
        self.message = None;
        self.filter.clear();
        self.selected = 0;
        self.row = 0;
        match &self.flow {
            Flow::Detail(_) => {
                let provider = self
                    .config
                    .models
                    .get(self.alias())
                    .map(|m| m.provider.clone())
                    .unwrap_or_default();
                self.flow = Flow::Models(provider);
                true
            }
            Flow::Models(_) => {
                self.flow = Flow::Providers;
                true
            }
            Flow::Providers => false,
        }
    }

    fn alias(&self) -> &str {
        match &self.flow {
            Flow::Detail(alias) => alias,
            _ => "",
        }
    }

    fn resolved(&self, alias: &str) -> Option<ResolvedModel> {
        self.config.resolve(Some(alias)).ok()
    }

    fn rows(&self) -> Vec<Row> {
        match (self.tab, &self.flow) {
            (Tab::All, _) => self.all_rows(),
            (Tab::Work, _) => self.work_rows(),
            (Tab::Models, Flow::Detail(alias)) => self.model_rows(alias),
            _ => Vec::new(),
        }
    }

    fn model_rows(&self, alias: &str) -> Vec<Row> {
        let Some(model) = self.config.models.get(alias) else {
            return Vec::new();
        };
        let resolved = self.resolved(alias);
        let window = resolved
            .as_ref()
            .and_then(|r| r.room)
            .map(|room| room.window)
            .or(resolved.as_ref().and_then(|r| r.context_window))
            .unwrap_or(204_800);
        let room = resolved.as_ref().and_then(|r| r.room);
        let (win, compact, summary, verbatim, after) = room.map_or_else(
            || (window, window / 2, 20_000, 16_000, 45_000),
            |r| {
                (
                    r.window,
                    r.compact_at,
                    r.summary_tokens,
                    r.verbatim_tokens,
                    r.after_compact_tokens,
                )
            },
        );
        let reply = resolved
            .as_ref()
            .and_then(|r| r.reply_tokens)
            .unwrap_or_else(|| model.max_output_size.unwrap_or((window / 8).min(32_000)));
        let learned = crate::config::learned::lookup(alias);
        let reported = model.max_context_size.unwrap_or(window);
        let (window_source, window_max) = if model.max_context_size.is_some() {
            ("set by you", reported)
        } else if learned.is_some_and(|n| n < window) {
            ("learned from a refusal", learned.unwrap_or(window))
        } else if resolved.as_ref().and_then(|r| r.context_window).is_some() {
            ("reported by the model", reported)
        } else {
            ("default", reported)
        };
        let section = format!("models.{alias}");
        let set = |key: &str| self.has_line(&section, key);
        let level = resolved
            .as_ref()
            .map(|r| r.thinking.label().to_string())
            .unwrap_or_else(|| "off".to_string());
        let level_source = if set("default_effort") {
            "set by you"
        } else if resolved
            .as_ref()
            .is_some_and(|r| r.levels.iter().any(|l| l.id == level))
        {
            "reported by the model"
        } else {
            "default"
        };
        let public_source = if set("public_only") {
            "set by you"
        } else {
            "default"
        };
        let levels = resolved
            .as_ref()
            .map(|r| r.levels.clone())
            .unwrap_or_else(crate::config::local_ladder);
        let num =
            |key: &'static str, label: &'static str, value: u64, min: u64, max: u64, source| Row {
                label,
                value: value.to_string(),
                source,
                action: Action::Number {
                    where_to: Where::Model,
                    key,
                    min,
                    max,
                },
            };

        vec![
            num(
                "max_context_size",
                "Context size",
                win,
                1_000,
                window_max.max(win),
                window_source,
            ),
            num(
                "compact_at",
                "Compact at",
                compact,
                (win / 2).max(1),
                win.saturating_sub(summary).max(1),
                set_source(set("compact_at")),
            ),
            num(
                "summary_tokens",
                "Summary",
                summary,
                1,
                win / 2,
                set_source(set("summary_tokens")),
            ),
            num(
                "verbatim_tokens",
                "Word for word",
                verbatim,
                1,
                win,
                set_source(set("verbatim_tokens")),
            ),
            num(
                "after_compact_tokens",
                "After compaction",
                after,
                1,
                (win / 2).max(1),
                set_source(set("after_compact_tokens")),
            ),
            num(
                "reply_tokens",
                "Reply length",
                reply,
                1,
                (win / 2).max(1),
                if set("reply_tokens") {
                    "set by you"
                } else if model.max_output_size.is_some() {
                    "reported by the model"
                } else {
                    "default"
                },
            ),
            Row {
                label: "Default thinking",
                value: level,
                source: level_source,
                action: Action::LevelPick(levels),
            },
            Row {
                label: "Public only",
                value: if resolved.as_ref().is_some_and(|r| r.public_only) {
                    "on"
                } else {
                    "off"
                }
                .to_string(),
                source: public_source,
                action: Action::Bool(Where::Model, "public_only"),
            },
        ]
    }

    fn all_rows(&self) -> Vec<Row> {
        let c = &self.config.compaction;
        [
            (
                "Summary",
                "summary_tokens",
                c.summary_tokens.unwrap_or(20_000),
            ),
            (
                "Word for word",
                "verbatim_tokens",
                c.verbatim_tokens.unwrap_or(16_000),
            ),
            (
                "User messages",
                "user_tokens",
                c.user_tokens.unwrap_or(5_000),
            ),
            (
                "After compaction",
                "after_compact_tokens",
                c.after_compact_tokens.unwrap_or(45_000),
            ),
        ]
        .into_iter()
        .map(|(label, key, value)| Row {
            label,
            value: value.to_string(),
            source: set_source(self.has_line("compaction", key)),
            action: Action::Number {
                where_to: Where::Compaction,
                key,
                min: 1,
                max: 1_000_000,
            },
        })
        .collect()
    }

    fn work_rows(&self) -> Vec<Row> {
        let a = &self.config.agent;
        vec![
            Row {
                label: "Work until done",
                value: a
                    .persistent_minutes
                    .map(|m| format!("{m} min"))
                    .unwrap_or_else(|| "60 min".to_string()),
                source: set_source(self.has_line("agent", "persistent_minutes")),
                action: Action::Number {
                    where_to: Where::Agent,
                    key: "persistent_minutes",
                    min: 0,
                    max: 600,
                },
            },
            Row {
                label: "Workers at once",
                value: a
                    .swarm_parallel
                    .map(|n| n.to_string())
                    .unwrap_or_else(|| "8".to_string()),
                source: set_source(self.has_line("agent", "swarm_parallel")),
                action: Action::Number {
                    where_to: Where::Agent,
                    key: "swarm_parallel",
                    min: 1,
                    max: 1000,
                },
            },
            Row {
                label: "Minutes per worker",
                value: a
                    .subagent_timeout
                    .map(|m| format!("{m} min"))
                    .unwrap_or_else(|| "30 min".to_string()),
                source: set_source(self.has_line("agent", "subagent_timeout")),
                action: Action::Number {
                    where_to: Where::Agent,
                    key: "subagent_timeout",
                    min: 0,
                    max: 600,
                },
            },
            Row {
                label: "Work folder",
                value: self.work_folder(),
                source: set_source(self.has_line("work", "folder")),
                action: Action::Text(Where::Work, "folder"),
            },
        ]
    }

    fn work_folder(&self) -> String {
        match self.config.work.folder.as_deref() {
            Some("") => "off".to_string(),
            Some(folder) => folder.to_string(),
            None => match crate::work::root(&self.config) {
                Some(root) => format!("{} (default)", crate::config::place::display(&root)),
                None => "off".to_string(),
            },
        }
    }

    fn level_choices(&self) -> Vec<(Option<String>, String)> {
        let Some(row) = self.rows().into_iter().nth(self.row) else {
            return Vec::new();
        };
        let Action::LevelPick(levels) = row.action else {
            return Vec::new();
        };
        let mut out = vec![(None, "default · provider's own level".to_string())];
        for level in levels {
            let note = if !level.label.is_empty() {
                format!("  {DIM}{}{RESET}", level.label)
            } else {
                String::new()
            };
            out.push((Some(level.id.clone()), format!("{}{note}", level.id)));
        }
        out
    }

    fn shown_levels(&self, query: &str) -> Vec<usize> {
        let all = self.level_choices();
        let query = query.to_ascii_lowercase();
        (0..all.len())
            .filter(|&i| query.is_empty() || all[i].1.to_ascii_lowercase().contains(&query))
            .collect()
    }

    pub(super) fn on_key(&mut self, key: KeyEvent, app: &mut App) -> bool {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        if key.code == KeyCode::Esc || (key.code == KeyCode::Char('c') && ctrl) {
            if self.edit.is_some() {
                self.edit = None;
                self.message = None;
            } else if !self.back() {
                return false;
            }
            return true;
        }
        if ctrl && !alt {
            match key.code {
                KeyCode::Char('p') => {
                    app.next_input = Some(Input::Command(
                        "provider".to_string(),
                        String::new(),
                        Vec::new(),
                    ));
                    return false;
                }
                KeyCode::Char('r') => {
                    app.next_input = Some(Input::Command(
                        "route".to_string(),
                        String::new(),
                        Vec::new(),
                    ));
                    return false;
                }
                _ => {}
            }
        }
        if !ctrl && !alt && self.edit.is_none() && !self.in_list() {
            match key.code {
                KeyCode::Char('p') => {
                    app.next_input = Some(Input::Command(
                        "provider".to_string(),
                        String::new(),
                        Vec::new(),
                    ));
                    return false;
                }
                KeyCode::Char('r') => {
                    app.next_input = Some(Input::Command(
                        "route".to_string(),
                        String::new(),
                        Vec::new(),
                    ));
                    return false;
                }
                _ => {}
            }
        }
        if let Some(edit) = self.edit.take() {
            match key.code {
                KeyCode::Enter => self.commit_edit(edit, app),
                KeyCode::Backspace => match edit {
                    Edit::Number(mut text) => {
                        text.pop();
                        self.message = None;
                        self.edit = Some(Edit::Number(text));
                    }
                    Edit::Level {
                        mut query,
                        selected,
                    } => {
                        query.pop();
                        self.edit = Some(Edit::Level { query, selected });
                    }
                    Edit::Text(mut text) => {
                        text.pop();
                        self.message = None;
                        self.edit = Some(Edit::Text(text));
                    }
                },
                KeyCode::Up => {
                    if let Edit::Level { query, selected } = edit {
                        self.edit = Some(Edit::Level {
                            query,
                            selected: selected.saturating_sub(1),
                        });
                    }
                }
                KeyCode::Down => {
                    if let Edit::Level { query, selected } = edit {
                        let count = self.shown_levels(&query).len();
                        self.edit = Some(Edit::Level {
                            query,
                            selected: (selected + 1).min(count.saturating_sub(1)),
                        });
                    }
                }
                KeyCode::Char(c) if !ctrl && !alt => match edit {
                    Edit::Number(mut text) => {
                        text.push(c);
                        self.message = None;
                        self.edit = Some(Edit::Number(text));
                    }
                    Edit::Level { mut query, .. } => {
                        query.push(c);
                        self.edit = Some(Edit::Level { query, selected: 0 });
                    }
                    Edit::Text(mut text) => {
                        text.push(c);
                        self.message = None;
                        self.edit = Some(Edit::Text(text));
                    }
                },
                _ => self.edit = Some(edit),
            }
            return true;
        }
        match key.code {
            KeyCode::Tab | KeyCode::Right | KeyCode::Left => {
                let dir = if matches!(key.code, KeyCode::Left) {
                    -1isize
                } else {
                    1
                };
                let tabs = [Tab::Models, Tab::All, Tab::Work];
                let at = tabs.iter().position(|t| *t == self.tab).unwrap_or(0);
                let next = (at as isize + dir).rem_euclid(tabs.len() as isize) as usize;
                self.tab = tabs[next];
                self.filter.clear();
                self.selected = 0;
                self.row = 0;
                self.message = None;
            }
            KeyCode::Char('1') => self.set_tab(Tab::Models),
            KeyCode::Char('2') => self.set_tab(Tab::All),
            KeyCode::Char('3') => self.set_tab(Tab::Work),
            KeyCode::Up => {
                if self.in_list() {
                    self.selected = self.selected.saturating_sub(1);
                } else {
                    self.row = self.row.saturating_sub(1);
                }
            }
            KeyCode::Down => {
                if self.in_list() {
                    let count = match &self.flow {
                        Flow::Providers => self.shown_providers().len(),
                        Flow::Models(provider) => self.shown_models(provider).len(),
                        Flow::Detail(_) => 0,
                    };
                    self.selected = (self.selected + 1).min(count.saturating_sub(1));
                } else {
                    let count = self.rows().len();
                    self.row = (self.row + 1).min(count.saturating_sub(1));
                }
            }
            KeyCode::Backspace => {
                if !self.filter.is_empty() {
                    self.filter.pop();
                    self.selected = 0;
                } else if !self.back() {
                }
            }
            KeyCode::Enter => self.activate(app),
            KeyCode::Char(c) if !ctrl && !alt && self.in_list() => {
                self.filter.push(c);
                self.selected = 0;
            }
            _ => {}
        }
        true
    }

    fn set_tab(&mut self, tab: Tab) {
        self.tab = tab;
        self.filter.clear();
        self.selected = 0;
        self.row = 0;
        self.message = None;
    }

    fn in_list(&self) -> bool {
        self.tab == Tab::Models && matches!(self.flow, Flow::Providers | Flow::Models(_))
    }

    fn activate(&mut self, app: &mut App) {
        self.message = None;
        match (self.tab, &self.flow) {
            (Tab::Models, Flow::Providers) => {
                let shown = self.shown_providers();
                if let Some(&i) = shown.get(self.selected) {
                    let provider = self.providers[i].0.clone();
                    self.flow = Flow::Models(provider);
                    self.filter.clear();
                    self.selected = 0;
                }
            }
            (Tab::Models, Flow::Models(provider)) => {
                let shown = self.shown_models(provider);
                if let Some(alias) = shown.get(self.selected).cloned() {
                    self.flow = Flow::Detail(alias);
                    self.row = 0;
                    self.filter.clear();
                }
            }
            _ => {
                let Some(row) = self.rows().into_iter().nth(self.row) else {
                    return;
                };
                match row.action {
                    Action::Number { .. } => self.edit = Some(Edit::Number(String::new())),
                    Action::Text(..) => self.edit = Some(Edit::Text(String::new())),
                    Action::LevelPick(_) => {
                        self.edit = Some(Edit::Level {
                            query: String::new(),
                            selected: 0,
                        });
                    }
                    Action::Bool(where_to, key) => {
                        let alias = self.alias().to_string();
                        let current = row.value == "on";
                        self.write(
                            where_to,
                            &alias,
                            key,
                            if current { "false" } else { "true" },
                            app,
                        );
                    }
                }
            }
        }
    }

    fn commit_edit(&mut self, edit: Edit, app: &mut App) {
        let Some(row) = self.rows().into_iter().nth(self.row) else {
            return;
        };
        let alias = self.alias().to_string();
        match (edit, row.action) {
            (
                Edit::Number(text),
                Action::Number {
                    where_to,
                    key,
                    min,
                    max,
                },
            ) => {
                if text.trim().is_empty() {
                    self.write(where_to, &alias, key, "", app);
                    return;
                }
                let Some(value) = parse_number(&text) else {
                    self.message = Some(format!(
                        "Allowed: {} to {} (120000, 120k, 0.5M). The old value is kept.",
                        fmt_number(min),
                        fmt_number(max)
                    ));
                    return;
                };
                if !(min..=max).contains(&value) {
                    self.message = Some(format!(
                        "Allowed: {} to {}. The old value is kept.",
                        fmt_number(min),
                        fmt_number(max)
                    ));
                    return;
                }
                self.write(where_to, &alias, key, &value.to_string(), app);
            }
            (Edit::Level { query, selected }, Action::LevelPick(_)) => {
                let all = self.level_choices();
                let shown = self.shown_levels(&query);
                let Some(&i) = shown.get(selected).or_else(|| shown.first()) else {
                    self.message = Some("No thinking level matches that.".to_string());
                    return;
                };
                let label = all[i].1.clone();
                self.write(
                    Where::Model,
                    &alias,
                    "default_effort",
                    all[i].0.as_deref().unwrap_or(""),
                    app,
                );
                self.message = Some(format!("Default thinking: {}.", text::plain(&label)));
            }
            (Edit::Text(text), Action::Text(where_to, key)) => {
                let value = text.trim();
                let stored = match value {
                    "off" | "none" | "-" => "off",
                    other => other,
                };
                self.write(where_to, &alias, key, stored, app);
            }
            _ => {}
        }
    }

    fn write(&mut self, where_to: Where, alias: &str, key: &str, value: &str, app: &mut App) {
        let path = crate::config::killi_home().join("config.toml");
        let parse = || (!value.is_empty()).then(|| value.parse::<u64>().unwrap_or(0));
        let result = match (where_to, key) {
            (Where::Model, "public_only") => {
                crate::config::set_model_bool(&path, alias, key, value == "true")
            }
            (Where::Model, "default_effort") => {
                crate::config::set_model_level(&path, alias, (!value.is_empty()).then_some(value))
            }
            (Where::Model, _) => crate::config::set_model_number(&path, alias, key, parse()),
            (Where::Compaction, _) => crate::config::set_compaction_number(&path, key, parse()),
            (Where::Agent, _) => crate::config::set_agent_number(&path, key, parse()),
            (Where::Work, "folder") => crate::config::set_work_folder(
                &path,
                match value {
                    "" => None,
                    "off" => Some(""),
                    other => Some(other),
                },
            ),
            (Where::Work, _) => Ok(()),
        };
        match result {
            Ok(()) => {
                self.refresh();
                app.settings_reload = true;
                self.message = Some(if value.is_empty() {
                    format!("{} back to default.", row_label(key))
                } else {
                    format!(
                        "{}: {}{}.",
                        row_label(key),
                        value,
                        if is_minutes(key) { " min" } else { "" }
                    )
                });
            }
            Err(e) => self.message = Some(gist(&format!("{e:#}")).to_string()),
        }
    }

    pub(super) fn render(&self, width: usize, height: usize) -> (Vec<String>, usize, usize) {
        let mut rows: Vec<String> = Vec::new();
        rows.push(fit(
            &title_rule(&format!("Settings · {}", self.tab.title()), width),
            width,
        ));
        let mut tabs = Vec::new();
        for (i, tab) in [Tab::Models, Tab::All, Tab::Work].into_iter().enumerate() {
            let label = format!("{} {}", i + 1, tab.title());
            if tab == self.tab {
                tabs.push(format!("{BOLD}{LAGOON}{label}{RESET}"));
            } else {
                tabs.push(format!("{DIM}{label}{RESET}"));
            }
        }
        rows.push(fit(
            &format!(
                "  {}  {FAINT}·{RESET} {DIM}p providers · r routes · Esc back{RESET}",
                tabs.join("  ")
            ),
            width,
        ));
        rows.push(String::new());

        match (self.tab, &self.flow) {
            (Tab::Models, Flow::Providers) => {
                let shown = self.shown_providers();
                rows.push(fit(
                    &format!(
                        "  {BOLD}Providers{RESET} {DIM}· {} · type to filter{RESET}",
                        shown.len()
                    ),
                    width,
                ));
                for (i, &at) in shown.iter().enumerate() {
                    let (name, models) = &self.providers[at];
                    let line = format!(
                        "  {} {:<24} {DIM}{} models{RESET}",
                        if i == self.selected {
                            format!("{LAGOON}❯{RESET}")
                        } else {
                            " ".to_string()
                        },
                        clip(name, 24),
                        models.len()
                    );
                    rows.push(fit(&line, width));
                }
                if shown.is_empty() {
                    rows.push(format!("  {DIM}No configured models match.{RESET}"));
                }
            }
            (Tab::Models, Flow::Models(provider)) => {
                let shown = self.shown_models(provider);
                rows.push(fit(
                    &format!(
                        "  {BOLD}{}{RESET} {DIM}· {} models · type to filter · Esc back{RESET}",
                        clip(provider, 40),
                        shown.len()
                    ),
                    width,
                ));
                for (i, alias) in shown.iter().enumerate() {
                    let window = self
                        .resolved(alias)
                        .and_then(|r| r.room)
                        .map(|r| format!("{} window", fmt_number(r.window)))
                        .unwrap_or_default();
                    let rest = self
                        .config
                        .resting(alias)
                        .map(|rest| format!("resting until {}", rest.label()))
                        .unwrap_or_default();
                    let line = format!(
                        "  {} {:<40} {DIM}{} {}{RESET}",
                        if i == self.selected {
                            format!("{LAGOON}❯{RESET}")
                        } else {
                            " ".to_string()
                        },
                        clip(alias, 40),
                        window,
                        rest
                    );
                    rows.push(fit(&line, width));
                }
                if shown.is_empty() {
                    rows.push(format!("  {DIM}No models match.{RESET}"));
                }
            }
            _ => {
                let alias = self.alias();
                let head = match (self.tab, alias.is_empty()) {
                    (Tab::Models, false) => {
                        format!("  {BOLD}{}{RESET} {DIM}· Esc back{RESET}", clip(alias, 50))
                    }
                    (Tab::All, _) => {
                        format!("  {BOLD}All models{RESET} {DIM}· [compaction]{RESET}")
                    }
                    _ => {
                        format!("  {BOLD}Work and workers{RESET} {DIM}· [agent] and [work]{RESET}")
                    }
                };
                rows.push(fit(&head, width));
                for (i, row) in self.rows().iter().enumerate() {
                    let marker = if i == self.row {
                        format!("{LAGOON}❯{RESET}")
                    } else {
                        " ".to_string()
                    };
                    let value = match (&self.edit, i == self.row) {
                        (Some(Edit::Number(text)), true) => {
                            format!("{LAGOON}{text}{RESET}{LAGOON}▌{RESET}")
                        }
                        (Some(Edit::Level { .. }), true) => {
                            format!("{LAGOON}type or pick a level{RESET}")
                        }
                        (Some(Edit::Text(text)), true) => {
                            format!("{LAGOON}{text}{RESET}{LAGOON}▌{RESET}")
                        }
                        _ => format!("{BOLD}{}{RESET}", row.value),
                    };
                    let line = format!(
                        "  {} {:<20} {} {DIM}{}{RESET}",
                        marker, row.label, value, row.source
                    );
                    rows.push(fit(&line, width));
                }
                if let Some(Edit::Level { query, selected }) = &self.edit {
                    rows.push(String::new());
                    let choices = self.level_choices();
                    let shown = self.shown_levels(query);
                    rows.push(format!(
                        "  {DIM}Default thinking level · Enter picks{RESET}"
                    ));
                    for (i, &at) in shown.iter().enumerate() {
                        let mark = if i == *selected {
                            format!("{LAGOON}❯{RESET}")
                        } else {
                            " ".to_string()
                        };
                        rows.push(fit(
                            &format!("  {mark} {}", text::plain(&choices[at].1)),
                            width,
                        ));
                    }
                }
            }
        }

        while rows.len() < height.saturating_sub(2) {
            rows.push(String::new());
        }
        if let Some(message) = &self.message {
            rows.push(fit(
                &format!("  {WARN}{}{RESET}", text::sanitize(message)),
                width,
            ));
        } else if self.edit.is_some() {
            rows.push(format!(
                "  {DIM}Enter saves · empty returns to default · Esc cancels{RESET}"
            ));
        } else {
            rows.push(format!(
                "  {DIM}↑↓ choose · Enter edits · Tab page · Esc back · p providers · r routes{RESET}"
            ));
        }
        rows.resize(height.max(1), String::new());
        let cursor = rows.len().saturating_sub(1);
        (rows, cursor, 0)
    }
}

fn set_source(set: bool) -> &'static str {
    if set { "set by you" } else { "default" }
}

fn row_label(key: &str) -> &str {
    match key {
        "max_context_size" => "Context size",
        "compact_at" => "Compact at",
        "summary_tokens" => "Summary",
        "verbatim_tokens" => "Word for word",
        "user_tokens" => "User messages",
        "after_compact_tokens" => "After compaction",
        "reply_tokens" => "Reply length",
        "default_effort" => "Default thinking",
        "public_only" => "Public only",
        "persistent_minutes" => "Work until done",
        "swarm_parallel" => "Workers at once",
        "subagent_timeout" => "Minutes per worker",
        "folder" => "Work folder",
        _ => key,
    }
}

fn is_minutes(key: &str) -> bool {
    matches!(key, "persistent_minutes" | "subagent_timeout")
}

fn fmt_number(n: u64) -> String {
    n.to_string()
        .chars()
        .rev()
        .collect::<Vec<_>>()
        .chunks(3)
        .map(|c| c.iter().collect::<String>())
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<Vec<_>>()
        .join(",")
}

pub(super) fn parse_number(text: &str) -> Option<u64> {
    let t = text.trim().to_ascii_lowercase().replace([',', '_'], "");
    let (digits, mult) = if let Some(d) = t.strip_suffix('k') {
        (d, 1_000u64)
    } else if let Some(d) = t.strip_suffix('m') {
        (d, 1_000_000u64)
    } else {
        (t.as_str(), 1)
    };
    if digits.is_empty() {
        return None;
    }
    if digits.contains('.') {
        if mult == 1 || digits.matches('.').count() != 1 {
            return None;
        }
        let value = digits.parse::<f64>().ok()? * mult as f64;
        (value.is_finite() && value >= 0.0 && value <= u64::MAX as f64).then_some(())?;
        Some(value.round() as u64)
    } else {
        digits.parse::<u64>().ok().and_then(|n| n.checked_mul(mult))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_plain_k_and_m_notation() {
        assert_eq!(parse_number("120000"), Some(120_000));
        assert_eq!(parse_number("120k"), Some(120_000));
        assert_eq!(parse_number("120K"), Some(120_000));
        assert_eq!(parse_number("0.5M"), Some(500_000));
        assert_eq!(parse_number("1,000,000"), Some(1_000_000));
        assert_eq!(parse_number("1.5k"), Some(1_500));
        assert_eq!(parse_number(""), None);
        assert_eq!(parse_number("-100"), None);
        assert_eq!(parse_number("1.5"), None);
        assert_eq!(parse_number("12x"), None);
    }

    #[test]
    fn the_work_folder_row_shows_the_default_and_what_you_set() {
        let dir = crate::test_temp::TempDir::new("killi-settings-work");
        let _home = crate::test_temp::Home::set(dir.path());
        fs::create_dir_all(dir.join("Documents")).unwrap();
        fs::create_dir_all(crate::config::killi_home()).unwrap();
        let mut settings = Settings::new();
        let row = |settings: &Settings| {
            settings
                .work_rows()
                .into_iter()
                .find(|row| row.label == "Work folder")
                .unwrap()
        };
        assert!(row(&settings).value.contains("Documents"));
        settings.config.work.folder = Some(String::new());
        assert_eq!(row(&settings).value, "off");
        settings.config.work.folder = Some("~/Work".to_string());
        assert_eq!(row(&settings).value, "~/Work");
    }

    #[test]
    fn settings_rows_show_value_and_source() {
        let dir = crate::test_temp::TempDir::new("killi-settings");
        let _home = crate::test_temp::Home::set(dir.path());
        fs::create_dir_all(crate::config::killi_home()).unwrap();
        let path = crate::config::killi_home().join("config.toml");
        fs::write(
            &path,
            "[models.\"acme/fast\"]\nprovider = \"acme\"\nmodel = \"fast\"\nmax_context_size = 100000\n",
        )
        .unwrap();
        let mut settings = Settings::new();
        settings.flow = Flow::Detail("acme/fast".to_string());
        let rows = settings.rows();
        assert_eq!(rows[0].label, "Context size");
        assert_eq!(rows[0].source, "set by you");
        assert!(rows.iter().any(|r| r.label == "Default thinking"));
        assert!(rows.iter().any(|r| r.label == "Public only"));
    }
}
