use std::path::Path;
use std::rc::Rc;

use anyhow::Result;

use crate::agent::{Agent, Controls, Settings, Sink};
use crate::config::{Config, DEFAULT_PERSISTENT_MINUTES, ResolvedModel};
use crate::delegation::{self, Delegation};
use crate::llm::Client;
use crate::mcp::Mcp;
use crate::prompt;
use crate::session::{self, Choice};
use crate::skills::Skills;
use crate::tools;

use super::{
    Setup, advisor_client, dedupe_eager, known, requested_model, subagent_timeout,
    trusted_project_eager,
};

impl Setup {
    pub async fn new(
        config: Config,
        cwd: &Path,
        model: Option<&str>,
        defer_key: bool,
    ) -> Result<Self> {
        let mut last = if model.is_none() {
            session::last_choice()
        } else {
            Choice::default()
        };
        let requested = requested_model(&config, model, &last, defer_key);
        if model.is_none()
            && let Some(alias) = &requested
        {
            last.model = Some(alias.clone());
        }
        match requested.as_deref() {
            Some(alias) => {
                if let Err(error) = config.resolve(Some(alias))
                    && (!defer_key || config.resolve_without_key(Some(alias)).is_err())
                {
                    return Err(error);
                }
            }
            None if !defer_key => {
                config.resolve(None)?;
            }
            None => {}
        }
        crate::config::prefetch(&config, requested.as_deref(), defer_key).await;
        crate::limits::set_context_window(Self::start_window(
            &config,
            requested.as_deref(),
            defer_key,
        ));
        let skills = Skills::discover(cwd, &config.skills.dirs);
        let memory = crate::memory::for_prompt();
        let work_root = crate::work::root_if(cwd, &config);
        let prompt = prompt::build_at(
            cwd,
            &skills,
            config.guidance(),
            &memory.items,
            work_root.as_deref(),
        );
        let mut tools = tools::definitions();
        if work_root.is_some() {
            tools.push(tools::project_definition());
        }
        if !skills.is_empty() {
            tools.push(crate::skills::definition());
        }
        let mut mcp = Mcp::load(cwd);
        let mut notes = mcp.take_problems();
        delegation::tool_definitions(&mut tools, &config);
        if config.routes.is_empty() {
            notes.push(delegation::ROUTE_NOTICE.to_string());
        }
        if memory.total > memory.items.len() {
            notes.push(format!(
                "memory.md holds {} entries; only the first {} fit in the prompt. /memory lists them all; remove some to make the rest apply.",
                memory.total,
                memory.items.len()
            ));
        }
        if let Some(gateway) = mcp.definition() {
            tools.push(gateway);

            let mut eager: Vec<String> = config
                .mcp
                .eager
                .iter()
                .filter(|name| !mcp.is_project(name))
                .cloned()
                .collect();
            let global_project: Vec<String> = config
                .mcp
                .eager
                .iter()
                .filter(|name| mcp.is_project(name))
                .cloned()
                .collect();
            eager.extend(trusted_project_eager(
                cwd,
                &mcp,
                &mut notes,
                &global_project,
            ));
            eager.retain(|name| mcp.names().contains(&name.as_str()));
            dedupe_eager(&mut eager);
            let (native, problems) = mcp.start_eager(&eager).await;
            tools.extend(native);
            notes.extend(problems);
        }
        if let Some(alias) = &config.advisor_model {
            let public_only = config
                .models
                .get(crate::config::split_key_suffix(alias).0)
                .is_some_and(|model| model.public_only);
            if public_only {
                notes.push(format!(
                    "advisor_model `{alias}` takes public data only, so the whole conversation would go to it; this session starts without the advisor. /advisor picks another."
                ));
            } else {
                match advisor_client(&config) {
                    Some(_) => tools.push(tools::advisor_definition()),
                    None => notes.push(format!(
                        "advisor_model `{alias}` can't run (unknown, filtered or without a key), so sessions start without the advisor; /advisor picks another."
                    )),
                }
            }
        }
        let settings = Settings {
            compact_at: config.agent.compact_at,
            budget: config.agent.budget(),
            plan_allow: config.agent.plan_allow.clone(),
            swarm_parallel: config.agent.swarm_parallel.unwrap_or(0),
            subagent_timeout: subagent_timeout(&config),
            persistent_minutes: config
                .agent
                .persistent_minutes
                .unwrap_or(DEFAULT_PERSISTENT_MINUTES),
            search: config.search.settings(),
            skills: skills.clone(),
            hooks: Rc::new(config.hooks.clone()),
            mcp: Rc::new(mcp),
            instruction_files: prompt.instruction_files.clone(),
            max_steps: config.agent.max_steps(),
            max_steps_interactive: config.agent.max_steps_interactive(),
            peer_task: false,
            global_max_subagents: config.agent.global_max_subagents.unwrap_or(0),
            orchestrator: config.advisor_orchestrate,
        };
        let delegation = Rc::new(Delegation::for_session(config.clone()));
        Ok(Self {
            config,
            cwd: cwd.to_path_buf(),
            model: model.map(String::from),
            last,
            prompt,
            tools,
            settings,
            skills,
            delegation,
            memory: memory.total,
            notes,
            defer_key,
        })
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    pub fn start(&self, controls: Controls, sink: Sink) -> Result<Agent> {
        self.start_on(self.client(&self.last)?, controls, sink)
    }

    fn start_window(config: &Config, requested: Option<&str>, defer_key: bool) -> Option<u64> {
        let resolve = |alias: Option<&str>| match alias {
            Some(alias) => config
                .resolve(Some(alias))
                .or_else(|error| {
                    if defer_key {
                        config.resolve_without_key(Some(alias))
                    } else {
                        Err(error)
                    }
                })
                .ok(),
            None if defer_key => config.resolve_without_key(None).ok(),
            None => config.resolve(None).ok(),
        };
        resolve(requested).and_then(|model| model.context_window)
    }

    pub fn start_on(&self, client: Client, controls: Controls, sink: Sink) -> Result<Agent> {
        let mut agent = Agent::new(
            client,
            &self.cwd,
            &self.prompt.text,
            self.tools.clone(),
            self.settings.clone(),
            controls,
            sink,
            self.delegation.clone(),
        )?;
        if let Some(backup) = self.backup_client() {
            agent.set_backup(backup);
        }
        self.arm_advisor(&mut agent);
        Ok(agent)
    }

    pub fn resume(&self, log: &Path, controls: Controls, sink: Sink) -> Result<Agent> {
        let (session, report) = session::Session::resume(log)?;
        self.resume_loaded(session, report, controls, sink)
    }

    pub fn resume_loaded(
        &self,
        session: session::Session,
        report: session::LoadReport,
        controls: Controls,
        sink: Sink,
    ) -> Result<Agent> {
        let client = self.client(&report.loaded.choice)?;
        let mut agent = Agent::resume_reported(
            client,
            self.backup_client(),
            &self.cwd,
            session,
            report,
            self.tools.clone(),
            self.settings.clone(),
            controls,
            sink,
            self.delegation.clone(),
        )?;
        self.arm_advisor(&mut agent);
        Ok(agent)
    }

    fn arm_advisor(&self, agent: &mut Agent) {
        if agent.has_advisor_tool()
            && let Some(advisor) = advisor_client(&self.config)
        {
            agent.set_advisor(advisor);
        }
    }

    fn backup_client(&self) -> Option<Client> {
        self.config
            .backup_model
            .as_deref()
            .filter(|alias| {
                self.config.model_allowed(alias) && self.config.resting(alias).is_none()
            })
            .and_then(|alias| self.config.resolve(Some(alias)).and_then(Client::new).ok())
    }

    fn client(&self, choice: &Choice) -> Result<Client> {
        let chosen = known(&self.config, choice).filter(|_| self.model.is_none());
        let requested = self.model.as_deref().or(chosen);
        let mut model = match requested {
            Some(alias) => match self.config.resolve(Some(alias)) {
                Ok(model) => model,
                Err(error) if self.defer_key => self
                    .config
                    .resolve_without_key(Some(alias))
                    .map_err(|_| error)?,
                Err(error) => return Err(error),
            },
            None => match self.config.resolve(None) {
                Ok(model) => model,
                Err(_) if self.defer_key => {
                    if self.config.default_model.is_some()
                        && let Err(broken) = self.config.resolve_without_key(None)
                    {
                        return Err(broken);
                    }
                    crate::limits::set_context_window(None);
                    return Client::new(ResolvedModel::unconfigured());
                }
                Err(error) => return Err(error),
            },
        };
        if let Some(effort) = choice
            .effort
            .as_ref()
            .filter(|e| chosen.is_some() && self.config.efforts(&model.alias).contains(e))
        {
            model.thinking = self.config.thinking_for_effort(&model.alias, effort);
        }
        crate::limits::set_context_window(model.context_window);
        Client::new(model)
    }
}
