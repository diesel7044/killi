use super::*;

mod kept;

use kept::without_bound_thinking;
pub(super) use kept::{estimate_tokens, kept_block, tail_start, trim_summary_request};

use crate::config::room::{Room, RoomSettings};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum CompactMode {
    Full,
    Reduced,
}

const MAX_FAILED_SUMMARIES: u32 = 3;

impl Agent {
    pub(super) fn effective_room(&self) -> Room {
        let mut room = self.client.model.room.unwrap_or_else(|| {
            let window = self
                .client
                .model
                .context_window
                .unwrap_or(crate::config::DEFAULT_COMPACT_AT);
            Room::new(
                window,
                self.client.model.thinking_tokens,
                self.client
                    .model
                    .reply_tokens
                    .or(self.client.model.max_output),
                RoomSettings {
                    agent_compact_at: self.settings.compact_at,
                    ..RoomSettings::default()
                },
            )
        });
        if let Some(cap) = self
            .settings
            .compact_at
            .map(|at| at.tokens(self.client.model.context_window))
            .filter(|cap| *cap > 0)
        {
            room.compact_at = room.compact_at.min(cap);
        }
        room.after_compact_tokens = room.after_compact_tokens.min(room.compact_at / 4 * 3);
        if let Some(fit) = crate::config::learned::fit_for(&self.client.model) {
            room.compact_at = memory_compact_at(room, fit);
        }
        room
    }

    fn estimate_ratio(&self) -> f64 {
        let billed = self.stats.context;
        let accounted = self.accounted_messages.min(self.messages.len());
        if billed == 0 || accounted == 0 {
            return 1.0;
        }
        let estimated = estimate_tokens(&self.messages[..accounted])
            .saturating_add(estimate_tokens(&self.tools));
        (billed as f64 / estimated.max(1) as f64).clamp(0.3, 1.0)
    }

    pub(super) fn context_now(&self) -> u64 {
        let suffix =
            estimate_tokens(&self.messages[self.accounted_messages.min(self.messages.len())..]);
        self.stats
            .context
            .saturating_add(real_tokens(suffix, self.estimate_ratio()))
    }

    pub(super) fn compaction_due(&self) -> bool {
        if self.auto_compaction_stopped
            || self
                .settings
                .compact_at
                .is_some_and(|at| at.tokens(self.client.model.context_window) == 0)
        {
            return false;
        }
        let compact_at = self.effective_room().compact_at;
        let now = self.context_now();
        now >= compact_at && now >= self.compact_floor + compact_at / 5
    }

    #[cfg(test)]
    pub async fn compact(&mut self, focus: Option<&str>) -> Result<()> {
        self.failed_summaries = 0;
        self.auto_compaction_stopped = false;
        self.compact_inner(focus, CompactMode::Full, true).await
    }

    pub async fn compact_standalone(&mut self, focus: Option<&str>) -> Result<()> {
        self.begin_budget();
        let remaining = self.budget.as_ref().and_then(budget::Budget::remaining);
        let work = self.compact_with(focus, CompactMode::Full);
        match remaining {
            Some(remaining) => tokio::time::timeout(remaining, work)
                .await
                .map_err(|_| budget::BudgetExhausted::Time)?,
            None => work.await,
        }
    }

    pub(super) async fn compact_with(
        &mut self,
        focus: Option<&str>,
        mode: CompactMode,
    ) -> Result<()> {
        self.compact_inner(focus, mode, false).await
    }

    async fn compact_inner(
        &mut self,
        focus: Option<&str>,
        mode: CompactMode,
        manual: bool,
    ) -> Result<()> {
        (self.sink)(Event::Notice("Compacting the conversation…".into()));
        let started = Instant::now();
        let before = self.context_now();
        let ratio = match mode {
            CompactMode::Full => self.estimate_ratio(),
            CompactMode::Reduced => (self.estimate_ratio() * 1.15).min(1.0),
        };
        let room = self.effective_room();
        let plan = room.in_estimates(ratio);
        self.spill_pending(plan)?;
        let result = self.ask_summary(focus, room, plan).await;
        match result {
            Ok(text) => {
                self.failed_summaries = 0;
                self.auto_compaction_stopped = false;
                let summary = format!(
                    "{mark} to save space. Full earlier messages stay in this session's log; read any of them with the `recall` tool: {{\"message\": N}} (optional \"around\": how many neighbours). Continue from where it left off; don't redo finished work.</system-reminder>\n\n<summary>\n{}\n</summary>",
                    text.trim(),
                    mark = crate::session::COMPACTED_MARK,
                );
                self.rebuild(Some(summary), plan, ratio, before, started, manual, None)
            }
            Err(error) if manual => Err(error),
            Err(error) => {
                self.failed_summaries += 1;
                let stopped = self.failed_summaries >= MAX_FAILED_SUMMARIES;
                if stopped {
                    self.auto_compaction_stopped = true;
                }
                let former = self
                    .messages
                    .get(1)
                    .and_then(|m| m["content"].as_str())
                    .filter(|text| text.starts_with(crate::session::COMPACTED_MARK))
                    .map(str::to_string);
                self.rebuild(
                    former,
                    plan,
                    ratio,
                    before,
                    started,
                    manual,
                    Some((&error, stopped)),
                )
            }
        }
    }

    fn spill_pending(&mut self, plan: Room) -> Result<()> {
        let Some(at) = kept::pending_from(&self.messages) else {
            return Ok(());
        };
        let fixed = estimate_tokens(&self.messages[..1])
            .saturating_add(estimate_tokens(&self.tools))
            .saturating_add(plan.summary_tokens)
            .saturating_add(1_000);
        let available = plan.window.saturating_sub(fixed);
        let mut messages = (*self.messages).clone();
        let mut sized: Vec<(usize, u64)> = (at..messages.len())
            .filter_map(|index| {
                let text = messages[index]["content"].as_str()?;
                Some((index, kept::estimate_text_tokens(text)))
            })
            .collect();
        let mut total: u64 = sized.iter().map(|(_, size)| *size).sum();
        if total <= available {
            return Ok(());
        }
        sized.sort_by_key(|(_, size)| std::cmp::Reverse(*size));
        let mut spilled = Vec::new();
        for (index, size) in sized {
            let room = available.saturating_sub(total.saturating_sub(size));
            if size <= room {
                continue;
            }
            let text = messages[index]["content"].as_str().unwrap_or_default();
            let Some(path) = tools::spill(&self.ctx, "prompt", text) else {
                continue;
            };
            let (head, tail) = kept::split_for_spill(text, room);
            let chars = text.chars().count();
            let left = chars.saturating_sub(head.chars().count() + tail.chars().count());
            let short = format!(
                "{head}\n\n[... {left} characters left out; the whole message is {chars} characters, saved in {}. Read it with the read tool, in pieces.]\n\n{tail}",
                path.display()
            );
            total = total.saturating_sub(size.saturating_sub(kept::estimate_text_tokens(&short)));
            messages[index]["content"] = short.into();
            spilled.push(path);
        }
        if spilled.is_empty() {
            return Ok(());
        }
        let paths: Vec<String> = spilled
            .iter()
            .map(|path| path.display().to_string())
            .collect();
        self.session.record(&json!({
            "type": "compaction",
            "cause": {"spilled": paths},
            "messages": messages,
            "message_numbers": self.message_numbers.clone(),
        }))?;
        self.messages = Rc::new(messages);
        self.share();
        (self.sink)(Event::Notice(format!(
            "The message was too big for the model's context, so killi saved it in {} and sent its beginning and end; read it in pieces with the read tool.",
            paths.join(", ")
        )));
        Ok(())
    }

    async fn ask_summary(&mut self, focus: Option<&str>, room: Room, plan: Room) -> Result<String> {
        let mut instruction = COMPACT_INSTRUCTION.to_string();
        if let Some(focus) = focus.filter(|f| !f.trim().is_empty()) {
            instruction.push_str(&format!(
                "\nThe user asked the summary to focus on: {focus}"
            ));
        }
        let instruction = json!({"role": "user", "content": instruction});
        let request = trim_summary_request(
            &self.messages,
            &instruction,
            plan.window.saturating_sub(estimate_tokens(&self.tools)),
            plan.summary_tokens,
        );
        let mut reply = self.summary_reply(&request, room.summary_tokens).await?;
        if reply.text.trim().is_empty() {
            let again = summary_follow_up(&request, &reply);
            reply = self.summary_reply(&again, room.summary_tokens).await?;
        }
        if reply.text.trim().is_empty() {
            let instead = if reply.tool_calls.is_empty() {
                match reply.reasoning.is_empty() {
                    true => "returned an empty summary".to_string(),
                    false => format!(
                        "only reasoned, {} characters, and wrote no summary",
                        reply.reasoning.chars().count()
                    ),
                }
            } else {
                let names: Vec<&str> = reply
                    .tool_calls
                    .iter()
                    .map(|call| call.name.as_str())
                    .collect();
                format!("called {} instead of writing a summary", names.join(", "))
            };
            self.session.record(&json!({
                "type": "warn", "message": format!("Compaction: the model {instead}, though asked twice.")}
            ))?;
            bail!("the model {instead}, though asked twice");
        }
        Ok(reply.text.trim().to_string())
    }

    async fn summary_reply(&mut self, request: &[Value], tokens: u64) -> Result<Reply> {
        let mut unsettled = super::request::Unsettled::new(&self.session, Some("compaction"));
        let reply = self
            .complete_with_fallback(request, Some(tokens), &mut unsettled)
            .await;
        self.settle(&mut unsettled)?;
        let reply = reply?;
        self.account_summary(&reply)?;
        Ok(reply)
    }

    #[allow(clippy::too_many_arguments)]
    fn rebuild(
        &mut self,
        summary: Option<String>,
        plan: Room,
        ratio: f64,
        before: u64,
        started: Instant,
        manual: bool,
        failure: Option<(&anyhow::Error, bool)>,
    ) -> Result<()> {
        let system_tokens = estimate_tokens(&self.messages[..1]);
        let summary_tokens = summary.as_deref().map_or(0, kept::estimate_text_tokens);
        let plan = Room {
            after_compact_tokens: plan
                .after_compact_tokens
                .saturating_sub(estimate_tokens(&self.tools)),
            ..plan
        };
        let tail_budget = plan.verbatim_tokens.min(
            plan.after_compact_tokens
                .saturating_sub(system_tokens)
                .saturating_sub(summary_tokens)
                .saturating_sub(plan.user_tokens),
        );
        let tail_match = tail_start(&self.messages, tail_budget);
        let tail_from = tail_match.unwrap_or(self.messages.len());

        let numbered: Vec<(u64, Value)> = self
            .message_numbers
            .iter()
            .copied()
            .zip(self.messages.iter().cloned())
            .collect();
        let (old_end, skipped): (usize, &[(u64, Value)]) = match tail_match {
            Some(at) => (at, &[]),
            None => {
                let at = self
                    .messages
                    .iter()
                    .rposition(|m| m["role"] == "assistant")
                    .unwrap_or(1);
                (at, &numbered[at.min(numbered.len())..])
            }
        };
        let old = &numbered[..old_end.min(numbered.len())];
        let tail = &numbered[tail_from.min(numbered.len())..];
        let tail_tokens = estimate_tokens(&tail.iter().map(|(_, m)| m.clone()).collect::<Vec<_>>());
        let state = self.held_state_lines();
        let tool_ends = crate::session::tool_ends(&self.session.log_path);
        let block = kept_block(
            old,
            skipped,
            plan,
            system_tokens,
            summary_tokens,
            tail_tokens,
            &tool_ends,
            &state,
        );

        let mut messages = vec![self.messages[0].clone()];
        let mut numbers = vec![self.message_numbers[0]];
        if let Some(text) = summary {
            messages.push(json!({"role": "user", "content": text}));
            numbers.push(self.next_message_number);
            self.next_message_number += 1;
        }
        if let Some(text) = block {
            messages.push(json!({"role": "user", "content": text}));
            numbers.push(self.next_message_number);
            self.next_message_number += 1;
        }
        let strip_thinking = crate::llm::drops_signed_thinking(&self.client.model.model);
        for (number, message) in tail {
            messages.push(without_bound_thinking(message, strip_thinking));
            numbers.push(*number);
        }
        let after = real_tokens(
            estimate_tokens(&messages).saturating_add(estimate_tokens(&self.tools)),
            ratio,
        );
        self.session.record(&json!({
            "type": "compaction",
            "cause": {"before": before, "after": after, "ms": millis(started.elapsed()), "manual": manual,
                      "failed": failure.map(|(e, _)| format!("{e:#}"))},
            "messages": messages,
            "message_numbers": numbers,
            "todos": self.todos,
            "floor": after,
        }))?;
        self.messages = Rc::new(messages);
        self.message_numbers = numbers;
        self.plan_announced = false;
        self.swarm_announced = false;
        self.swarm_cap.set(0);
        self.concise_announced = false;
        self.skydive_announced = false;
        self.orchestrate_announced = false;
        self.goal_announced = None;
        self.model_announced = None;
        self.peers_announced.clear();
        self.repeats.clear();
        self.near_repeats.clear();
        self.instructions.forget_told();
        self.share();
        self.after_compaction();
        if self.depth > 0 && self.controls.plan.get() {
            self.push(json!({"role": "user", "content": super::subagent::CHILD_PLAN_ON}))?;
            self.plan_announced = true;
        }
        if self.depth > 0 && !self.pair_exec {
            self.push(json!({"role": "user", "content": super::subagent::CHILD_REMINDER}))?;
        }
        let took = format_duration(started.elapsed());
        match failure {
            None => (self.sink)(Event::Notice(format!(
                "Compacted {before} -> {after} tokens in {took}."
            ))),
            Some((error, stopped)) => {
                let held = crate::config::learned::parse_fit(&format!("{error:#}"))
                    .filter(|fit| fit.memory_fit)
                    .and_then(|fit| fit.fits);
                let mut note = match held {
                    Some(tokens) => format!(
                        "The model's memory held only {tokens} tokens; compacting and going on."
                    ),
                    None => format!(
                        "Compaction failed: {error:#}. Kept the earlier summary, killi's own blocks and the newest messages."
                    ),
                };
                if stopped {
                    note.push_str(" Automatic compaction stopped after 3 failed summaries; /compact still works.");
                }
                (self.sink)(Event::Notice(note));
            }
        }
        Ok(())
    }

    fn held_state_lines(&self) -> Vec<String> {
        let mut parts: Vec<String> = tasks_note(&self.todos).into_iter().collect();
        let mut running = self.ctx.tasks.borrow().running();
        if self.depth == 0 {
            running.extend(
                self.controls
                    .background
                    .borrow()
                    .tasks
                    .iter()
                    .filter(|(_, task)| !task.ended())
                    .map(|(id, task)| format!("task {id} (subagent: {})", task.label)),
            );
        }
        if !running.is_empty() {
            parts.push(format!(
                "Still running in the background: {}. Read one with task_output; stop with task_stop what nothing needs anymore.",
                running.join(", ")
            ));
        }
        parts
            .into_iter()
            .map(|part| neutralize_reminder_tags(&part).into_owned())
            .collect()
    }

    fn account_summary(&mut self, reply: &Reply) -> Result<()> {
        self.stats.requests += 1;
        self.account(
            &reply.usage,
            None,
            None,
            None,
            reply.reasoning_kept(),
            reasoning_evidence(reply),
        )
    }

    pub(super) fn after_compaction(&mut self) {
        self.pending_prompt = None;
        self.stats.context = 0;
        self.accounted_messages = self.messages.len();
        self.compact_floor = estimate_tokens(&self.messages);
    }
}

fn real_tokens(estimated: u64, ratio: f64) -> u64 {
    (estimated as f64 * ratio).ceil() as u64
}

pub(super) fn memory_compact_at(room: Room, fit: u64) -> u64 {
    let start = fit
        .saturating_sub(room.summary_tokens)
        .saturating_sub(4_096);
    let floor = room.after_compact_tokens.saturating_add(fit / 4);
    room.compact_at.min(start.max(floor))
}

pub(super) fn summary_client(client: &Client, tokens: u64) -> Client {
    let mut client = client.clone();
    client.model.set_thinking(lowest_thinking(&client.model));
    let thinking = client.model.thinking_tokens.unwrap_or(0);
    client.model.reply_tokens = Some(tokens.saturating_sub(thinking).max(1));
    client
}

fn lowest_thinking(model: &crate::config::ResolvedModel) -> Thinking {
    if model.levels.iter().any(|level| level.id == "off") {
        return Thinking::Off;
    }
    model
        .levels
        .iter()
        .filter(|level| level.thinking_tokens.is_some_and(|n| n > 0))
        .min_by_key(|level| level.thinking_tokens)
        .map(|level| Thinking::Effort(level.id.clone()))
        .unwrap_or(Thinking::Off)
}

fn format_duration(took: Duration) -> String {
    let secs = took.as_secs();
    if secs >= 60 {
        format!("{}m {}s", secs / 60, secs % 60)
    } else if secs > 0 {
        format!("{secs}s")
    } else {
        format!("{}ms", took.as_millis())
    }
}

pub(super) const SUMMARY_NOT_RUN: &str = "Not run: this request asks for the summary as text. Write the summary now, without calling any tool.";

pub(super) const EMPTY_SUMMARY: &str = "<system-reminder>Your reply to the summary request was empty. Write the summary now, as plain text in your reply, without calling any tool.</system-reminder>";

pub(super) fn summary_follow_up(request: &[Value], reply: &Reply) -> Vec<Value> {
    let calls: Vec<(String, ToolCall)> = reply
        .tool_calls
        .iter()
        .enumerate()
        .map(|(n, call)| {
            let id = if call.id.is_empty() {
                format!("call_{}", n + 1)
            } else {
                call.id.clone()
            };
            (id, call.clone())
        })
        .collect();
    let mut again = request.to_vec();
    again.push(super::request::assistant_message(reply, &calls));
    if calls.is_empty() {
        again.push(json!({"role": "user", "content": EMPTY_SUMMARY}));
    } else {
        let mut output = tools::Output::error(SUMMARY_NOT_RUN);
        dispatch::neutralize_in_place(&mut output.text);
        for (id, _) in &calls {
            again.push(json!({"role": "tool", "tool_call_id": id, "content": output.text}));
        }
    }
    again
}

pub(super) const COMPACT_INSTRUCTION: &str = "<system-reminder>The conversation is about to be compacted to save space. Write a summary that lets you continue the work without the earlier messages. Don't call tools. If an earlier summary is included, update it: keep everything in it that is still true and add what is new; don't retell it from scratch. Use these sections:
## Goal
What the user wants, with their constraints and preferences.
## Decisions and why
Choices made and the reasons for them.
## State of the work
What is done and what is in progress.
## Facts and numbers
Names, paths, commands, exact error texts, measurements.
## Open questions
What is still unknown or waiting on the user.
## Next steps
Exactly what to do next.
Be specific: names, paths, commands, error messages. A request shown as `/name …` ran that skill, whose text isn't kept: load it again with the `skill` tool if the work still needs it. Write in the user's language.</system-reminder>";
