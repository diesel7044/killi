use std::fs;
use std::path::PathBuf;
use std::rc::Rc;

use anyhow::Result;
use serde_json::{Value, json};

use super::*;

impl Agent {
    pub fn working_dir(&self) -> PathBuf {
        self.ctx.cwd()
    }

    pub(super) fn project(&mut self, args: &Value) -> tools::Output {
        if self.controls.plan.get() {
            return tools::Output::error(
                "Plan mode is on, so a project can't be opened or made yet. Finish the plan and call exit_plan_mode.",
            );
        }
        if self.depth > 0 || self.settings.peer_task {
            return tools::Output::error("Only the main session can open or make projects.");
        }
        if !self.ctx.at_work_root() {
            return tools::Output::error(
                "The project tool works only at the root of the work folder; you are already in a project.",
            );
        }
        let Some(root) = self.ctx.work_root.clone() else {
            return tools::Output::error("There is no work folder to make a project in.");
        };
        let name = args["name"].as_str().unwrap_or_default().trim();
        if !crate::project::valid_name(name) {
            return tools::Output::error(
                "A project name uses plain letters, digits and hyphens only, with no date.",
            );
        }
        let opened = match args["action"].as_str().unwrap_or_default() {
            "open" => crate::project::open(&root, name),
            "new" => {
                crate::project::create(&root, name, args["purpose"].as_str().unwrap_or_default())
            }
            _ => return tools::Output::error("project needs `action` \"open\" or \"new\"."),
        };
        let opened = match opened {
            Ok(opened) => opened,
            Err(error) => return tools::Output::error(format!("{error:#}")),
        };
        let made = opened.created;
        match self.enter_project(&opened.dir) {
            Ok(()) => tools::Output::ok(format!(
                "Working in {} now ({}). Relative paths and bash run there.",
                opened.dir.display(),
                if made { "made" } else { "opened" }
            ))
            .brief(format!("{} {}", if made { "new" } else { "open" }, name)),
            Err(error) => tools::Output::error(format!("{error:#}")),
        }
    }

    fn enter_project(&mut self, dir: &std::path::Path) -> Result<()> {
        self.ctx.set_cwd(dir);
        let tmp = dir.join("tmp");
        if tmp.is_dir() {
            self.ctx.set_spill_dir(&tmp);
        }
        self.instructions = crate::prompt::Instructions::new(dir, &[], &crate::memory::path());
        self.reload_folder_settings(dir);
        self.session.record(&json!({"type": "cwd", "cwd": dir}))?;
        let rules = ["AGENTS.md", "agents.md"]
            .iter()
            .map(|name| dir.join(name))
            .find(|path| path.is_file())
            .and_then(|path| fs::read_to_string(path).ok())
            .filter(|text| !text.trim().is_empty());
        let mut note = format!(
            "<system-reminder>The session now works in {}; relative paths and bash run there. Keep the project by its own rules when it has them: a line in LOG.md, STATUS.md, and a commit after each action.</system-reminder>",
            dir.display()
        );
        if let Some(rules) = rules {
            note.push_str(&format!(
                "\n\n<file path=\"{}\">\n{}\n</file>",
                dir.join("AGENTS.md").display(),
                super::neutralize_reminder_tags(rules.trim())
            ));
        }
        self.note_for_next_prompt(note);
        Ok(())
    }

    fn reload_folder_settings(&mut self, dir: &std::path::Path) {
        let Ok(config) = crate::config::Config::load() else {
            return;
        };
        let skills = crate::skills::Skills::discover(dir, &config.skills.dirs);
        let mut settings = (*self.settings).clone();
        settings.skills = skills;
        settings.mcp = Rc::new(crate::mcp::Mcp::load(dir));
        self.settings = Rc::new(settings);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::{Controls, tests::idle_agent};
    use crate::test_temp::TempDir;

    fn at_root(root: &std::path::Path) -> Agent {
        let mut agent = idle_agent("project-move", Controls::default(), Rc::new(|_| {}));
        let ctx = Rc::get_mut(&mut agent.ctx).expect("a fresh agent owns its context");
        ctx.work_root = Some(root.to_path_buf());
        ctx.set_cwd(root);
        agent
    }

    #[test]
    fn a_new_project_moves_the_session_inside() {
        let dir = TempDir::new("killi-agent-project");
        let _home = crate::test_temp::Home::set(dir.path());
        let root = dir.path().join("Documents");
        fs::create_dir_all(&root).unwrap();
        let mut agent = at_root(&root);
        let out = agent.project(&json!({"action": "new", "name": "app", "purpose": "x"}));
        assert!(!out.is_error, "{}", out.text);
        let app = root.join("app");
        assert_eq!(agent.working_dir(), app);
        assert_eq!(agent.ctx.spill_dir(), app.join("tmp"));
        assert!(!agent.ctx.at_work_root());
    }

    #[test]
    fn an_existing_project_is_opened_inside() {
        let dir = TempDir::new("killi-agent-project-open");
        let _home = crate::test_temp::Home::set(dir.path());
        let root = dir.path().join("Documents");
        fs::create_dir_all(root.join("app")).unwrap();
        let mut agent = at_root(&root);
        let out = agent.project(&json!({"action": "open", "name": "app"}));
        assert!(!out.is_error, "{}", out.text);
        assert_eq!(agent.working_dir(), root.join("app"));
    }

    #[test]
    fn the_project_tool_works_only_at_the_root() {
        let dir = TempDir::new("killi-agent-project-root");
        let _home = crate::test_temp::Home::set(dir.path());
        let root = dir.path().join("Documents");
        let inside = root.join("app");
        fs::create_dir_all(&inside).unwrap();
        let mut agent = at_root(&root);
        agent.ctx.set_cwd(&inside);
        let out = agent.project(&json!({"action": "open", "name": "app"}));
        assert!(out.is_error, "{}", out.text);
    }
}
