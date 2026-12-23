use super::*;

impl Agent {
    pub fn count_cut_off(&mut self) {
        let left = self.cut_off.take();
        add_stats(&mut self.stats, &left);
    }

    pub(in crate::agent) fn child(
        &mut self,
        label: &str,
        slot: Option<Slot>,
        fork: bool,
        prompt: String,
        kind: Option<&str>,
        private_data: bool,
    ) -> Job {
        self.child_inner(label, slot, fork, prompt, kind, private_data, false)
    }

    #[allow(clippy::too_many_arguments)]
    fn child_inner(
        &mut self,
        label: &str,
        slot: Option<Slot>,
        fork: bool,
        prompt: String,
        kind: Option<&str>,
        private_data: bool,
        reserved: bool,
    ) -> Job {
        let name = kind.filter(|kind| !kind.is_empty()).unwrap_or("");
        if name.is_empty() {
            return Err(tools::Output::error(format!(
                "Name a route: {}",
                self.delegation.names().join(", ")
            )));
        }
        if self.delegation.kind(name).is_none() {
            return Err(tools::Output::error(
                if self.delegation.names().is_empty() {
                    crate::delegation::NO_ROUTES.into()
                } else {
                    format!(
                        "No route `{name}`. Routes: {}.",
                        self.delegation.names().join(", ")
                    )
                },
            ));
        }
        let rested = crate::delegation::rested_models();
        let clients = match self
            .delegation
            .candidates(name, private_data, &rested, &HashSet::new())
        {
            Ok(clients) => clients,
            Err(why) => return Err(tools::Output::error(why)),
        };
        let Some(first) = clients.first() else {
            return Err(tools::Output::error(crate::delegation::NO_ROUTES));
        };
        let route = Route::default();
        let task = prompt;
        let key = crate::llm::pacer::key_of(&first.model);
        self.subagent_on(
            label,
            slot,
            fork,
            &route,
            name,
            Some(first.clone()),
            reserved,
        )
        .map(|agent| Child {
            agent,
            sent: child_prompt(&task),
            route,
            candidates: clients,
            private_data,
            key,
        })
        .map_err(|e| tools::Output::error(format!("Could not start the worker: {e:#}")))
    }

    pub(super) fn reserved_child(
        &mut self,
        label: &str,
        slot: Option<Slot>,
        prompt: String,
        kind: Option<&str>,
        private_data: bool,
    ) -> Job {
        self.child_inner(label, slot, false, prompt, kind, private_data, true)
    }

    pub(in crate::agent) fn pair_tools(&self) -> Rc<Vec<Value>> {
        Rc::new(
            self.tools
                .iter()
                .filter(|tool| {
                    !matches!(
                        tool["function"]["name"].as_str(),
                        Some(tools::route::ADVISOR | tools::route::EXIT_PLAN_MODE)
                    )
                })
                .cloned()
                .collect(),
        )
    }

    pub(in crate::agent) fn child_tools(&self) -> Rc<Vec<Value>> {
        Rc::new(
            self.tools
                .iter()
                .filter(|tool| {
                    !matches!(
                        tool["function"]["name"].as_str(),
                        Some(
                            tools::route::ADVISOR
                                | tools::route::AGENT
                                | tools::route::AGENT_SWARM
                                | tools::route::AGENT_MESSAGE
                                | tools::route::EXIT_PLAN_MODE
                        )
                    )
                })
                .cloned()
                .collect(),
        )
    }

    #[cfg(test)]
    pub(in crate::agent) fn subagent(
        &mut self,
        label: &str,
        slot: Option<Slot>,
        fork: bool,
        route: &Route,
        kind: Option<&str>,
    ) -> Result<Agent> {
        self.subagent_on(label, slot, fork, route, kind.unwrap_or(""), None, false)
    }

    #[allow(clippy::too_many_arguments)]
    fn subagent_on(
        &mut self,
        label: &str,
        slot: Option<Slot>,
        fork: bool,
        route: &Route,
        kind: &str,
        client: Option<Rc<Client>>,
        reserved: bool,
    ) -> Result<Agent> {
        if !reserved && let Some(budget) = &self.budget {
            budget.admit_subagent()?;
        }
        let client = client.unwrap_or_else(|| self.client.clone());
        let tools = self.child_tools();
        let different_model = client.model.model != self.client.model.model
            || client.model.alias != self.client.model.alias
            || client.model.thinking != self.client.model.thinking;
        self.children += 1;
        let (mut session, used) = self.session.child(self.children)?;
        self.children = used;
        let history: Vec<Value> = if fork {
            self.messages[..self.current_reply].to_vec()
        } else {
            vec![self.messages[0].clone()]
        };
        let messages = Rc::new(history);
        let (inherited_context, inherited_len) = if fork {
            (self.stats.context, messages.len())
        } else {
            (0, 0)
        };
        session.record(&json!({"type": "session", "id": session.id, "version": env!("CARGO_PKG_VERSION"), "model": client.model.alias, "context_window": client.model.context_window, "effort": client.model.thinking.label(), "route": kind, "tools": *tools}))?;
        session.record(&json!({"type": "compaction", "messages": *messages}))?;
        let mut agent = self.child_agent(
            client,
            session,
            messages,
            tools,
            label,
            slot,
            route,
            inherited_context,
            inherited_len,
        );

        if self.controls.plan.get() {
            agent.push(json!({"role": "user", "content": CHILD_PLAN_ON}))?;
            agent.plan_announced = true;
        }
        if !fork {
            agent.date = String::new();
            agent.instructions.take_found();
            agent.instructions.forget_told();
        }
        if !fork || different_model {
            agent.model_announced = None;
        }
        Ok(agent)
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::agent) fn child_agent(
        &self,
        client: Rc<Client>,
        session: Session,
        messages: Rc<Vec<Value>>,
        tools: Rc<Vec<Value>>,
        label: &str,
        slot: Option<Slot>,
        route: &Route,
        inherited_context: u64,
        inherited_len: usize,
    ) -> Agent {
        let sink = route.sink(self.sink.clone(), label.to_string(), slot);
        let ctx = Rc::new(self.ctx.detached());
        ctx.images.set(client.model.capabilities.image_in);
        Agent {
            client: Rc::new(
                (*client)
                    .clone()
                    .with_surface(crate::config::Surface::Subagent),
            ),
            backup: self.backup.clone().map(|client| {
                Rc::new(
                    (*client)
                        .clone()
                        .with_surface(crate::config::Surface::Subagent),
                )
            }),
            advisor: None,
            tools,
            messages,
            ctx,
            delegation: self.delegation.clone(),
            cache_key: self.cache_key.clone(),
            session,
            stats: Stats {
                context: inherited_context,
                ..Stats::default()
            },
            local_guard: None,
            message_numbers: Vec::new(),
            next_message_number: 1,
            failed_summaries: 0,
            auto_compaction_stopped: false,
            step_output_tokens: Cell::new(0),
            controls: Controls {
                background: self.controls.background.clone(),
                steer: Rc::default(),
                plan: self.controls.plan.clone(),
                verbosity: Rc::default(),
                mode: Rc::default(),
                changed: Rc::default(),
                end_thinking: Rc::default(),
                skydive: Rc::default(),
                goal: Rc::default(),
                interactive: false,
                aside: Rc::default(),
                here: self.controls.here.clone(),
                peer_notes: Rc::default(),
            },
            settings: self.settings.clone(),
            budget: self.budget.clone(),
            swarm_parallel: Cell::new(self.swarm_parallel.get()),
            swarm_cap: Cell::new(0),
            sink,
            ids: self.ids.clone(),
            repeats: HashMap::new(),
            awake: self.awake.clone(),
            near_repeats: NearRepeats::default(),
            deferred_messages: Vec::new(),
            accounted_messages: inherited_len,
            compact_floor: 0,
            swarm_used: 0,
            learned_this_turn: false,
            partial_swarm: None,
            partial_agents: HashMap::new(),
            reasoning_noted: false,
            todos: Vec::new(),
            calls_since_todo: 0,
            plan_announced: self.plan_announced,
            swarm_announced: false,
            concise_announced: false,
            skydive_announced: false,
            orchestrate_announced: false,
            goal_announced: None,
            model_announced: self.model_announced.clone(),
            peers_announced: Vec::new(),
            interrupted: false,
            failed_on: None,
            depth: self.depth + 1,
            route: route.under(&self.cut_off),
            cut_off: Rc::default(),
            paused: Default::default(),
            children: 0,
            pair: None,
            pair_exec: false,
            current_reply: 0,
            session_started: true,
            date: self.date.clone(),
            snapshot_wait: None,
            persistent_minutes: self.persistent_minutes,
            clock: self.clock.clone(),
            #[cfg(target_os = "macos")]
            skydive_window: Default::default(),
            instructions: self.instructions.clone(),
            #[cfg(test)]
            result_cap_override: None,
            next_notes: Vec::new(),
            pending_prompt: None,
            hook_notified: RefCell::default(),
        }
    }
}
