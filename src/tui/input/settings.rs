use super::super::*;

impl App {
    pub(in crate::tui) fn toggle_plan(&mut self) {
        let on = !self.controls.plan.get();
        self.controls.plan.set(on);
        self.notice(if on {
            "Plan mode on: the agent researches and plans; writes are blocked until you approve its plan."
        } else {
            "Plan mode off."
        });
        self.save_plan(on);
    }

    fn save_plan(&mut self, on: bool) {
        let path = crate::config::killi_home().join("config.toml");
        match crate::config::set_plan_mode(&path, on) {
            Ok(()) => {
                self.saved_plan = on;
                self.notice(&format!("Saved to {}.", path.display()));
            }
            Err(e) => self.error_report(&e),
        }
    }

    pub(in crate::tui) fn sync_saved_plan(&mut self) {
        let on = self.controls.plan.get();
        if on != self.saved_plan {
            self.save_plan(on);
        }
    }

    pub(in crate::tui) fn set_mode(&mut self, name: &str) {
        let Some(mode) = Mode::parse(&name.to_lowercase()) else {
            let names: Vec<_> = Mode::ALL.iter().map(|m| m.name()).collect();
            let hint = match Verbosity::parse(&name.to_lowercase()) {
                Some(_) => format!(" Reply length moved to /verbosity {name}."),
                None => String::new(),
            };
            self.error(&format!(
                "No mode “{name}”; choose {}.{hint}",
                names.join(" or ")
            ));
            return;
        };
        self.controls.mode.set(mode);
        self.notice(&format!("Mode {}: {}.", mode.name(), mode.about()));
        let path = crate::config::killi_home().join("config.toml");
        match crate::config::set_mode(&path, mode) {
            Ok(()) => self.notice(&format!("Saved to {}.", path.display())),
            Err(e) => self.error_report(&e),
        }
    }

    pub(in crate::tui) fn set_verbosity(&mut self, name: &str) {
        let Some(verbosity) = Verbosity::parse(&name.to_lowercase()) else {
            let names: Vec<_> = Verbosity::ALL.iter().map(|v| v.name()).collect();
            self.error(&format!(
                "No verbosity “{name}”; choose {}.",
                names.join(" or ")
            ));
            return;
        };
        self.controls.verbosity.set(verbosity);
        self.notice(&format!(
            "Verbosity {}: {}.",
            verbosity.name(),
            verbosity.about()
        ));
        let path = crate::config::killi_home().join("config.toml");
        match crate::config::set_verbosity(&path, verbosity) {
            Ok(()) => self.notice(&format!("Saved to {}.", path.display())),
            Err(e) => self.error_report(&e),
        }
    }

    pub(in crate::tui) fn set_until_done(&mut self, agent: &mut Agent, arg: &str) {
        match agent.set_until_done(arg) {
            Ok(note) => self.notice(&note),
            Err(e) => self.error_report(&e),
        }
    }

    pub(in crate::tui) fn answer_now(&mut self) {
        if self.thinking.is_none()
            || !self
                .controls
                .aside
                .borrow()
                .client()
                .is_some_and(|client| client.can_end_thinking())
        {
            return;
        }
        self.controls.end_thinking.notify_waiters();
        self.notice("asked for the answer");
    }
}
