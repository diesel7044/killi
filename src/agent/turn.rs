use super::leftovers;
use super::orchestrator::{MAX_REVIEWS, Stage};
use super::*;

const MAX_CONTINUATIONS: u32 = 3;

const GOAL_RESUME_PROMPT: &str = "<system-reminder>The user resumed the session goal. Continue its unfinished work now.</system-reminder>";

const LEFT_RUNNING: &str = "Stop with task_stop what nothing needs anymore, such as a server or watcher started for a test or a check. If one should keep running, say so in your reply.";

pub(super) const STEERED: &str = "<system-reminder>The message(s) above arrived while you were working on an earlier message in this same turn. They add to it and don't replace it, unless one says to stop or change course: finish everything still standing from the earlier message too, in an order that makes sense, before your final reply.</system-reminder>";

pub(super) const SKIPPED_EARLIER: &str = "<system-reminder>Tool calls for an earlier user message in this turn were skipped when a newer message arrived, and your reply may cover only the newer one. Before you finish, re-check every user message in this turn: do anything still standing from the earlier ones now, in an order that makes sense, unless a later message told you to drop or replace it. If everything still standing is already done, say so in one short sentence. Don't repeat your last reply.</system-reminder>";

impl Agent {
    pub async fn run(&mut self, user: &str, images: &[Image]) -> Result<(String, Stop)> {
        self.run_bounded(user, images, true).await
    }

    pub async fn wake(&mut self) -> Result<(String, Stop)> {
        self.run_bounded(background::WAKE_PROMPT, &[], false).await
    }

    pub async fn continue_goal(&mut self) -> Result<(String, Stop)> {
        self.run_bounded(GOAL_RESUME_PROMPT, &[], false).await
    }

    async fn run_bounded(
        &mut self,
        user: &str,
        images: &[Image],
        typed: bool,
    ) -> Result<(String, Stop)> {
        let root = self.depth == 0;
        if root && !self.settings.peer_task {
            self.begin_budget();
        }
        let remaining = if root {
            self.budget.as_ref().and_then(budget::Budget::remaining)
        } else {
            None
        };
        let work = Box::pin(self.run_prompt(user, images, typed));
        let outcome = match remaining {
            Some(remaining) => match tokio::time::timeout(remaining, work).await {
                Ok(result) => result,
                Err(_) => {
                    self.recover()?;
                    Ok((String::new(), Stop::Budget(budget::BudgetExhausted::Time)))
                }
            },
            None => work.await,
        };
        if outcome.is_ok() {
            self.close_request_goal()?;
        }
        outcome
    }

    async fn run_prompt(
        &mut self,
        user: &str,
        images: &[Image],
        typed: bool,
    ) -> Result<(String, Stop)> {
        let _awake = (self.depth == 0).then(|| self.awake.hold());
        let _busy = (self.depth == 0).then(|| background::Busy::new(&self.controls.background));

        self.repeats.clear();
        self.near_repeats.clear();
        self.swarm_used = 0;
        self.count_cut_off();
        self.learned_this_turn = false;
        self.pending_prompt = None;

        let typed = typed && self.depth == 0 && !self.settings.peer_task;
        if typed {
            self.arm_until_done(user)?;
        }

        let submitted = if typed {
            self.hook("UserPromptSubmit", None, json!({"prompt": user}))
                .await
        } else {
            Default::default()
        };
        if let Some(reason) = submitted.block {
            return Err(anyhow!("a hook blocked this prompt: {reason}"));
        }
        let persistent = self.depth == 0 && self.goal().is_some_and(|goal| goal.running());
        let deadline = persistent.then(|| self.goal_deadline()).flatten();
        let goal_text = self.goal().map(|goal| goal.text).unwrap_or_default();
        let mut notes = Vec::new();
        if persistent {
            notes.push(persistent::start_note(self, &goal_text, deadline));
        }
        let failed_on = self.failed_on.take();
        if std::mem::take(&mut self.interrupted) {
            notes.push(interrupted_note(
                &self.messages,
                &self.todos,
                failed_on.as_deref(),
            ));
        }
        notes.extend(std::mem::take(&mut self.next_notes));
        notes.extend(self.settings.mcp.take_notes());
        let changed = self.instructions.changed();
        if !changed.is_empty() {
            notes.push(format!(
                "These instruction files changed on disk since your instructions were loaded; read them again and follow the current version: {}",
                changed.join(", ")
            ));
        }
        if self.instructions.memory_changed() {
            notes.push(
                "The user's memory changed since your prompt was built; call `memory` with no arguments to read the current list before relying on the one in your prompt."
                    .to_string(),
            );
        }

        if !std::mem::replace(&mut self.session_started, true) && !self.settings.peer_task {
            let source = if self.messages.len() > 1 {
                "resume"
            } else {
                "startup"
            };
            notes.extend(
                self.hook("SessionStart", None, json!({"source": source}))
                    .await
                    .context,
            );
        }

        let carried = notes.clone();
        notes.extend(submitted.context);

        if let Some(note) = self.note_date() {
            notes.push(note);
        }

        self.push_peer_notes()?;
        self.deliver_background()?;
        let at = self.messages.len();
        let content = if notes.is_empty() {
            user.to_string()
        } else {
            format!(
                "<system-reminder>{}</system-reminder>\n\n{user}",
                notes.join("\n")
            )
        };
        self.push(json!({"role": "user", "content": content}))?;
        self.push_images(images)?;
        self.pending_prompt = Some(PendingPrompt {
            at,
            count: self.messages.len() - at,
            notes: carried,
        });

        if let Some(note) = self.orchestrate(Stage::Plan).await {
            self.push(json!({"role": "user", "content": note}))?;
        }

        if self.depth == 0 && self.controls.verbosity.get() == Verbosity::UltraConcise {
            self.push(json!({"role": "user", "content": verbosity::ON}))?;
            self.concise_announced = true;
        }
        if let Some(prompt) = self.pending_prompt.as_mut() {
            prompt.count = self.messages.len() - prompt.at;
        }
        let mut continuations = 0;

        let mut continued_text = String::new();

        let mut held = String::new();
        let mut persistent_answer = String::new();
        let mut overflow_compactions = 0;
        let mut media_stripped = false;
        let mut screen = None;
        let mut skydive_only = false;
        let mut stop_blocks = 0;
        let mut told_unfinished = 0;
        let mut told_left_running = false;
        let mut told_open_tasks = false;

        let mut goal_checks = 0;
        let mut goal_check_due = true;

        let mut skipped_unchecked = false;

        let mut told_unstarted = false;
        let mut leftovers = leftovers::Leftovers::start(&self.ctx);
        let mut told_leftovers = false;
        let mut no_progress = 0;
        let mut seen_texts: HashSet<String> = HashSet::new();
        let mut called = false;
        let mut reviews: u32 = 0;
        let (cap, _) = self.step_limit();
        let mut steps: u32 = 0;
        let mut wrapping = false;
        loop {
            if persistent && deadline.is_some_and(|at| self.now() >= at) {
                let reason = self
                    .goal()
                    .and_then(|goal| goal.deadline_ms)
                    .map(|deadline| format!("Deadline passed at {deadline} UNIX ms."))
                    .unwrap_or_else(|| "Deadline passed.".to_string());
                self.block_goal(&reason)?;
                return Ok((answer(held, continued_text), Stop::Completed));
            }
            if self.pending_steer() {
                skydive_only = false;
            }
            self.before_request().await?;
            if !wrapping && let Some(cap) = cap.filter(|cap| steps >= *cap) {
                wrapping = true;
                self.ask_to_wrap_up(cap)?;
            }
            let sent_screen = screen.is_some();
            #[cfg(target_os = "macos")]
            if !sent_screen {
                self.skydive_window = Default::default();
            }
            let reply = match self.request(screen.take()).await {
                Ok(reply) => reply,
                Err(error) if overflow_compactions < 3 && is_overflow(&error) => {
                    overflow_compactions += 1;
                    let restore = self.note_does_not_fit(&error);
                    let compacted = self.compact_with(None, CompactMode::Reduced).await;
                    if let Some(restore) = restore {
                        restore.restore(self);
                    }
                    match compacted {
                        Ok(()) => {}
                        Err(error) if error.downcast_ref::<budget::BudgetExhausted>().is_some() => {
                            let reason = *error.downcast_ref::<budget::BudgetExhausted>().unwrap();
                            self.recover()?;
                            return Ok((answer(held, continued_text), Stop::Budget(reason)));
                        }
                        Err(error) => return Err(error),
                    }
                    wrapping = false;
                    continue;
                }
                Err(error) if sent_screen && is_media(&error) => {
                    self.push(json!({"role": "user", "content": "<system-reminder>The provider rejected the Skydive screenshot. Retrying without it.</system-reminder>"}))?;
                    continue;
                }
                Err(error) if !media_stripped && is_media(&error) && self.has_images() => {
                    media_stripped = true;
                    self.strip_images(&error)?;
                    continue;
                }
                Err(error) if error.downcast_ref::<budget::BudgetExhausted>().is_some() => {
                    let reason = *error.downcast_ref::<budget::BudgetExhausted>().unwrap();
                    self.recover()?;
                    return Ok((answer(held, continued_text), Stop::Budget(reason)));
                }
                Err(error) => return Err(error),
            };
            steps += 1;

            overflow_compactions = 0;
            media_stripped = false;
            let truncated = reply.finish_reason.as_deref() == Some("length");
            if truncated && thought_only(&reply) {
                let keep = self.can_keep_cut_thought(&reply);
                if keep {
                    self.record_reply(&reply)?;
                } else {
                    self.drop_cut_thought(&reply)?;
                }
                if continuations < MAX_CONTINUATIONS {
                    continuations += 1;
                    self.push(json!({"role": "user", "content": if keep { CUT_THINKING_CONTINUE } else { CUT_THINKING }}))?;
                    continue;
                }
                if !keep {
                    self.end_wrap_up(&[], stop_blocks > 0).await?;
                }
                let stop = if wrapping {
                    Stop::StepLimit
                } else {
                    Stop::MaxTokens
                };
                return Ok((answer(held, continued_text), stop));
            }
            let calls = self.record_reply(&reply)?;
            if wrapping {
                self.end_wrap_up(&calls, stop_blocks > 0).await?;
                continued_text.push_str(&reply.text);
                return Ok((answer(held, continued_text), Stop::StepLimit));
            }
            if calls.is_empty() {
                if persistent
                    && !truncated
                    && let Some(before) = persistent::before_done(&reply.text)
                {
                    let running = self.ctx.tasks.borrow().running();
                    if self.depth == 0
                        && self.clean_up_note(
                            &mut leftovers,
                            &mut told_leftovers,
                            running,
                            &mut held,
                            &reply,
                        )?
                    {
                        continue;
                    }
                    self.finish_goal("")?;
                    return Ok((
                        persistent::final_answer(persistent_answer, held, continued_text, before),
                        Stop::Completed,
                    ));
                }
                if truncated && continuations < MAX_CONTINUATIONS {
                    continuations += 1;
                    continued_text.push_str(&reply.text);
                    self.push(json!({"role": "user", "content": "<system-reminder>Your reply was cut off at the output token limit. Continue exactly where it stopped.</system-reminder>"}))?;
                    continue;
                }
                if self.pending_steer() {
                    if persistent {
                        let mut all_text = continued_text;
                        all_text.push_str(&reply.text);
                        return Ok((answer(held, all_text), Stop::Completed));
                    }
                    continue;
                }
                if !truncated && skipped_unchecked {
                    skipped_unchecked = false;
                    (self.sink)(Event::Notice(
                        "A message typed meanwhile skipped tool calls for an earlier request. Asked the agent to check it too before finishing."
                            .into(),
                    ));
                    self.push(json!({"role": "user", "content": SKIPPED_EARLIER}))?;
                    continue;
                }

                if !truncated
                    && told_unfinished < MAX_UNFINISHED
                    && !self.background_working()
                    && let Some((notice, note)) = unfinished(
                        &reply.text,
                        typed && !called && !told_unstarted && continued_text.is_empty(),
                    )
                {
                    let again = told_unfinished > 0;
                    told_unfinished += 1;
                    told_unstarted |= note == UNSTARTED;
                    (self.sink)(Event::Notice(
                        if again {
                            "The reply stopped short again. Asked the agent to go on once more."
                        } else {
                            notice
                        }
                        .into(),
                    ));
                    self.push(json!({"role": "user", "content": if again { ANNOUNCED_AGAIN } else { note }}))?;

                    if note == UNSTARTED && !again {
                        self.hold_reply(&mut held, &reply.text);
                    }
                    continue;
                }

                if self.depth == 0 && self.controls.interactive && !truncated && !told_left_running
                {
                    let left = self.ctx.tasks.borrow_mut().left_running();
                    if !left.is_empty() {
                        told_left_running = true;
                        let left = left.join(", ");
                        (self.sink)(Event::Notice(format!(
                            "Still running: {left}. Asked the agent to stop what nothing needs."
                        )));
                        self.push(json!({"role": "user", "content": format!("<system-reminder>Still running: {left}. {LEFT_RUNNING}</system-reminder>")}))?;
                        continue;
                    }
                }

                if !truncated
                    && !told_open_tasks
                    && !self.background_working()
                    && !ends_with_question(&reply.text)
                    && let Some(note) = open_tasks_note(&self.todos)
                {
                    told_open_tasks = true;
                    (self.sink)(Event::Notice(
                        "The task list still has open items. Asked the agent to update it.".into(),
                    ));
                    self.push(json!({"role": "user", "content": note}))?;
                    self.hold_reply(&mut held, &reply.text);
                    continue;
                }
                if !truncated
                    && goal_check_due
                    && goal_checks < goal::MAX_CHECKS
                    && let Some(note) = self.goal_check_note()
                {
                    goal_checks += 1;
                    goal_check_due = false;
                    (self.sink)(Event::Notice(
                        "The session goal still stands. Asked the agent to check it before ending the turn."
                            .into(),
                    ));
                    self.push(json!({"role": "user", "content": note}))?;
                    continue;
                }
                if !truncated
                    && reviews < MAX_REVIEWS
                    && !self.background_working()
                    && !ends_with_question(&reply.text)
                    && let Some(note) = self.orchestrate(Stage::Review).await
                {
                    reviews += 1;
                    (self.sink)(Event::Notice(
                        "The orchestrator asked the agent to keep going.".into(),
                    ));
                    self.push(json!({"role": "user", "content": note}))?;
                    self.hold_reply(&mut held, &reply.text);
                    continue;
                }
                let stop = self
                    .hook(
                        self.stop_event(),
                        None,
                        json!({"stop_hook_active": stop_blocks > 0}),
                    )
                    .await;
                let stopped_by_hook = stop.halt.is_some();
                let hook_continued = stop.block.is_some() && stop_blocks < 3;
                if let Some(reason) = &stop.halt {
                    (self.sink)(Event::Notice(format!("A hook ended the turn: {reason}")));
                } else if let Some(reason) = stop.block.filter(|_| stop_blocks < 3) {
                    stop_blocks += 1;
                    self.push(json!({"role": "user", "content": format!("<system-reminder>A hook asked you to keep going: {reason}</system-reminder>")}))?;
                    self.hold_reply(&mut held, &reply.text);
                    continue;
                }
                if !truncated && self.depth == 0 {
                    let running = if told_left_running {
                        Vec::new()
                    } else {
                        self.ctx.tasks.borrow().running()
                    };
                    if self.clean_up_note(
                        &mut leftovers,
                        &mut told_leftovers,
                        running,
                        &mut held,
                        &reply,
                    )? {
                        continue;
                    }
                }
                let mut all_text = continued_text.clone();
                all_text.push_str(&reply.text);
                let final_text = answer(held.clone(), all_text);
                if persistent && !truncated && !stopped_by_hook && !hook_continued {
                    if let Some(before) = persistent::before_done(&reply.text) {
                        self.finish_goal("")?;
                        return Ok((
                            persistent::final_answer(
                                persistent_answer,
                                held,
                                continued_text,
                                before,
                            ),
                            Stop::Completed,
                        ));
                    }
                    let out_of_time = deadline.is_some_and(|at| self.now() >= at);
                    if out_of_time {
                        let reason = self
                            .goal()
                            .and_then(|goal| goal.deadline_ms)
                            .map(|deadline| format!("Deadline passed at {deadline} UNIX ms."))
                            .unwrap_or_else(|| "Deadline passed.".to_string());
                        self.block_goal(&reason)?;
                        return Ok((final_text, Stop::Completed));
                    }
                    if self.pending_steer() {
                        return Ok((final_text, Stop::Completed));
                    }
                    let changed = self.controls.changed.replace(false);
                    let text = reply.text.trim();
                    let fresh = !text.is_empty()
                        && persistent::before_done(&reply.text).is_none()
                        && seen_texts.insert(text.to_string());
                    if fresh || changed {
                        no_progress = 0;
                    } else {
                        no_progress += 1;
                    }
                    if no_progress >= persistent::MAX_NO_PROGRESS {
                        self.block_goal(&format!(
                            "Stopped after {} rounds without progress.",
                            persistent::MAX_NO_PROGRESS
                        ))?;
                        (self.sink)(Event::Notice(format!(
                            "Work until done stopped after {} rounds without progress.",
                            persistent::MAX_NO_PROGRESS
                        )));
                        return Ok((final_text, Stop::Completed));
                    }
                    continued_text.push_str(&reply.text);
                    continued_text.push_str("\n\n");
                    persistent_answer = final_text;
                    (self.sink)(Event::Notice(format!(
                        "Work until done: continuing within the request; {}.",
                        persistent::deadline_text(deadline)
                    )));
                    self.push(json!({
                        "role": "user",
                        "content": persistent::continue_note(&goal_text, deadline)
                    }))?;
                    continue;
                }
                continued_text.push_str(&reply.text);
                return Ok((
                    answer(held, continued_text),
                    if truncated {
                        Stop::MaxTokens
                    } else {
                        Stop::Completed
                    },
                ));
            }
            called = true;
            if let Some(reason) = self.budget.as_ref().and_then(budget::Budget::exhausted) {
                for (id, _) in calls {
                    self.push(json!({"role":"tool", "tool_call_id":id, "content":format!("Not run: {reason}.")}))?;
                }
                return Ok((answer(held, continued_text), Stop::Budget(reason)));
            }
            if !calls.iter().all(|(_, call)| bookkeeping(call)) {
                held.clear();

                continued_text.clear();
            }

            told_unfinished = 0;
            goal_check_due = true;
            let ran_from = self.messages.len();
            if skydive_only && calls.iter().any(|(_, call)| call.name != "skydive") {
                for (id, _) in calls {
                    self.push(json!({"role":"tool", "tool_call_id":id, "content":"Not run: after seeing a window, only skydive is allowed until the user sends a message."}))?;
                }
                return Ok((
                    "Skydive stopped: other tools need a new message from you.".into(),
                    Stop::Completed,
                ));
            }
            leftovers.watch(&calls, &self.ctx.cwd());
            let batch = self.execute_calls(calls, truncated).await?;
            leftovers.done();
            screen = batch.screen;
            skydive_only |= screen.is_some();
            if self
                .messages
                .get(ran_from..)
                .is_some_and(|ran| ran.iter().any(super::dispatch::skipped_for_message))
            {
                skipped_unchecked = true;
            }
            if batch.stop {
                return Ok((String::new(), Stop::RepeatBreaker));
            }
        }
    }

    fn clean_up_note(
        &mut self,
        leftovers: &mut leftovers::Leftovers,
        told: &mut bool,
        running: Vec<String>,
        held: &mut String,
        reply: &Reply,
    ) -> Result<bool> {
        if *told {
            return Ok(false);
        }
        *told = true;
        let Some(note) = leftovers.note(running) else {
            return Ok(false);
        };
        (self.sink)(Event::Notice(
            "Some things from this turn are still open. Asked the agent to clean up before answering."
                .into(),
        ));
        self.push(json!({"role": "user", "content": note}))?;
        self.hold_reply(held, &reply.text);
        Ok(true)
    }

    fn note_date(&mut self) -> Option<String> {
        let today = crate::prompt::today();
        if today == self.date {
            return None;
        }
        let first = self.date.is_empty();
        self.date = today.clone();
        Some(if first {
            format!(
                "Today's date is {today}. A reminder restates it if the day changes mid-session."
            )
        } else {
            format!(
                "The date changed. Today's date is {today}; rely on this over any earlier date."
            )
        })
    }

    pub(super) async fn before_request(&mut self) -> Result<()> {
        if self.compaction_due() {
            let before = self.context_now();
            if let Err(error) = self.compact_with(None, CompactMode::Full).await {
                self.compact_floor = before;
                (self.sink)(Event::Notice(format!(
                    "Compaction failed: {error:#}. Continuing without it."
                )));
            }
        }

        if !self.date.is_empty()
            && let Some(note) = self.note_date()
        {
            self.push(json!({"role": "user", "content": format!("<system-reminder>{note}</system-reminder>")}))?;
        }
        let steered: Vec<_> = self.controls.steer.borrow_mut().drain(..).collect();
        let steered_any = !steered.is_empty();
        for (text, images) in steered {
            self.push(json!({"role": "user", "content": text}))?;
            self.push_images(&images)?;
        }
        if steered_any {
            self.push(json!({"role": "user", "content": STEERED}))?;
        }
        let plan = self.controls.plan.get();
        if plan != self.plan_announced && self.depth == 0 {
            self.plan_announced = plan;
            self.push(json!({"role": "user", "content": if plan { plan::ON } else { plan::OFF }}))?;
        }
        let swarm_cap = self.swarm_parallel.get();
        if self.depth == 0
            && self.has_delegation_tool()
            && (!self.swarm_announced || self.swarm_cap.get() != swarm_cap)
        {
            self.swarm_announced = true;
            self.swarm_cap.set(swarm_cap);
            self.push(json!({"role": "user", "content": swarm::on(swarm_cap)}))?;
        }
        if self.depth == 0
            && self.has_delegation_tool()
            && crate::delegation::needs_delegation_reminder(
                &self.messages,
                !self.delegation.names().is_empty(),
            )
        {
            self.push(json!({"role": "user", "content": crate::delegation::DELEGATE_REMINDER}))?;
        }
        let concise = self.controls.verbosity.get() == Verbosity::UltraConcise;
        if concise != self.concise_announced && self.depth == 0 {
            self.concise_announced = concise;
            self.push(json!({"role": "user", "content": if concise { verbosity::ON } else { verbosity::OFF }}))?;
        }
        let skydive = self.controls.skydive.get().is_some();
        if skydive != self.skydive_announced && self.depth == 0 && !self.settings.peer_task {
            self.skydive_announced = skydive;
            self.push(json!({"role": "user", "content": if skydive { skydive::ON } else { skydive::OFF }}))?;
        }
        let orchestrate = self.orchestrating();
        if orchestrate != self.orchestrate_announced && self.depth == 0 {
            self.orchestrate_announced = orchestrate;
            self.push(json!({"role": "user", "content": if orchestrate { crate::mode::ON } else { crate::mode::OFF }}))?;
        }
        self.announce_goal()?;
        if let Some(note) = model_note(&self.client)
            && self.model_announced.as_deref() != Some(&note)
        {
            self.model_announced = Some(note.clone());
            self.push(json!({"role": "user", "content": note}))?;
        }
        self.push_peer_notes()?;
        self.deliver_background()?;
        if let Some(note) = self.peers_note() {
            self.push(json!({"role": "user", "content": note}))?;
        }
        if self.calls_since_todo >= STALE_TASKS_AFTER
            && let Some(note) = stale_tasks_note(&self.todos, self.calls_since_todo)
        {
            self.calls_since_todo = 0;
            self.push(json!({"role": "user", "content": note}))?;
        }
        if self.depth == 0 {
            let finished = self.ctx.tasks.borrow_mut().newly_finished();
            if !finished.is_empty() {
                let text = format!(
                    "<system-reminder>{} Read the output with task_output.</system-reminder>",
                    finished.join(" ")
                );
                self.push(json!({"role": "user", "content": text}))?;
            }
        }
        let found = self.instructions.take_found();
        if !found.is_empty() {
            let list: String = found.iter().map(|p| format!("\n- {p}")).collect();
            self.push(json!({"role": "user", "content": format!("<system-reminder>These AGENTS.md files apply to paths you just used but aren't in your instructions. Read them before changing anything in those folders:{list}</system-reminder>")}))?;
        }
        if self.depth == 0 && self.expire_goal()? {
            self.announce_goal()?;
            bail!(
                "The session goal passed its deadline and is blocked; extend it with /goal deadline or clear it."
            );
        }
        Ok(())
    }

    pub fn retract(&mut self) -> Result<bool> {
        let Some(prompt) = self.pending_prompt.take() else {
            return Ok(false);
        };
        let end = prompt.at + prompt.count;
        if prompt.count == 0
            || self.messages.len() < end
            || self.messages[prompt.at]["role"] != "user"
        {
            return Ok(false);
        }
        let mut kept = (*self.messages).clone();
        kept.drain(prompt.at..end);
        let mut numbers = self.message_numbers.clone();
        numbers.drain(prompt.at..end);
        let recorded = self.session.record(&json!({
            "type": "compaction",
            "cause": {"retracted": prompt.at},
            "messages": kept,
            "message_numbers": numbers,
        }));
        if let Err(error) = recorded {
            self.pending_prompt = Some(prompt);
            return Err(error);
        }
        self.messages = Rc::new(kept);
        self.message_numbers = numbers;
        self.accounted_messages = self.accounted_messages.min(prompt.at);
        self.date.clear();
        let mut notes = prompt.notes;
        notes.append(&mut self.next_notes);
        self.next_notes = notes;
        self.share();
        Ok(true)
    }

    fn push_peer_notes(&mut self) -> Result<()> {
        let notes: Vec<String> = self.controls.peer_notes.borrow_mut().drain(..).collect();
        for note in notes {
            self.push(json!({"role": "user", "content": note}))?;
        }
        Ok(())
    }
}
