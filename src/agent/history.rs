use super::*;

impl Agent {
    pub fn recover(&mut self) -> Result<()> {
        let missing = unanswered(&self.messages);
        let partial = self.partial_swarm.take();
        for id in &missing {
            if let Some((text, is_error)) = self.partial_agents.get(id).cloned() {
                let text = neutralize_reminder_tags(&text).into_owned();
                let content = if text.len() > self.result_cap() {
                    self.shorten(&text)
                } else {
                    text
                };
                self.push_meta(
                    json!({"role": "tool", "tool_call_id": id, "content": content}),
                    Some(json!({"name": "agent", "is_error": is_error})),
                )?;
                self.partial_agents.remove(id);
                continue;
            }
            let content = match &partial {
                Some(partial) if partial.id == *id => {
                    let outputs: Vec<tools::Output> = partial
                        .results
                        .iter()
                        .map(|result| match result {
                            Some((text, false)) => tools::Output::ok(text.clone()),
                            Some((text, true)) => tools::Output::error(text.clone()),
                            None => tools::Output::error("Interrupted by the user before this subagent finished, so it has no result."),
                        })
                        .collect();
                    neutralize_reminder_tags(
                        &swarm::report(
                            &self.ctx,
                            &partial.items,
                            &outputs,
                            &partial.logs,
                            self.result_cap(),
                        )
                        .text,
                    )
                    .into_owned()
                }
                _ if self.messages.iter().flat_map(|message| {
                    message["tool_calls"].as_array().into_iter().flatten()
                }).any(|call| call["id"] == *id && call["function"]["name"] == "agent") => {
                    "Interrupted before this agent finished. It may have performed work or caused side effects; inspect its subagent log before retrying.".to_string()
                }
                _ => "Interrupted before this finished; it may have partly run, so check its effects before running it again.".to_string(),
            };
            self.push(json!({"role": "tool", "tool_call_id": id, "content": content}))?;
        }
        if !missing.is_empty()
            || self
                .messages
                .last()
                .is_some_and(|m| m["role"] == "user" || m["role"] == "tool")
        {
            self.interrupted = true;
        }
        Ok(())
    }

    pub fn recover_failed(&mut self, error: &str) -> Result<()> {
        self.recover()?;
        self.failed_on = self.interrupted.then(|| error.to_string());
        Ok(())
    }

    pub fn note_for_next_prompt(&mut self, note: String) {
        self.next_notes.push(note);
    }

    pub fn take_steered(&mut self) -> Vec<Steered> {
        self.controls.steer.borrow_mut().drain(..).collect()
    }

    pub fn pending_steer(&self) -> bool {
        !self.controls.steer.borrow().is_empty()
    }

    pub(super) fn shorten(&self, text: &str) -> String {
        let cap = self.result_cap();
        let head_limit = 6_000_usize.min(cap.saturating_mul(3) / 4).max(512);
        let tail_limit = 2_000_usize.min(cap.saturating_mul(1) / 4).max(256);
        if text.len() <= head_limit + tail_limit {
            return text.to_string();
        }
        let head = truncate(text, head_limit);
        let mut tail_start = text.len().saturating_sub(tail_limit);
        while !text.is_char_boundary(tail_start) {
            tail_start += 1;
        }
        let saved = match tools::spill(&self.ctx, "result", text) {
            Some(path) => format!("the full result is saved at {}", path.display()),
            None => "the full result could not be saved".into(),
        };
        let omitted = text[head.len()..tail_start].chars().count();
        let tokens = text.chars().count().div_ceil(2) as u64 + 4;
        format!(
            "{head}\n\n[… {omitted} characters omitted of {} characters ({} bytes, about {tokens} tokens); {saved}. Read it with the read tool.]\n\n{}",
            text.chars().count(),
            text.len(),
            &text[tail_start..]
        )
    }

    pub(super) fn unique_id(&mut self, raw: &str) -> String {
        let mut id = if raw.is_empty() {
            format!("call_{}", self.ids.len() + 1)
        } else {
            raw.to_string()
        };
        let base = id.clone();
        let mut n = 2;
        while !self.ids.insert(id.clone()) {
            id = format!("{base}__{n}");
            n += 1;
        }
        id
    }

    pub(super) fn push(&mut self, message: Value) -> Result<()> {
        self.push_meta(message, None)
    }

    pub(super) fn push_meta(&mut self, message: Value, meta: Option<Value>) -> Result<()> {
        if message["role"] == "user" && !unanswered(&self.messages).is_empty() {
            self.deferred_messages.push((message, meta));
            return Ok(());
        }
        let tool = message["role"] == "tool";
        self.append_message(message, meta)?;
        if tool && !self.deferred_messages.is_empty() && unanswered(&self.messages).is_empty() {
            for (message, meta) in std::mem::take(&mut self.deferred_messages) {
                self.append_message(message, meta)?;
            }
        }
        Ok(())
    }

    fn append_message(&mut self, message: Value, meta: Option<Value>) -> Result<()> {
        let number = self.next_message_number;
        self.next_message_number += 1;
        let mut entry = json!({"type": "message", "n": number, "message": message});
        if let Some(meta) = meta {
            entry["tool"] = meta;
        }
        self.session.record(&entry)?;
        Rc::make_mut(&mut self.messages).push(message);
        self.message_numbers.push(number);
        self.share();
        Ok(())
    }
}

impl Agent {
    pub(super) fn announce_goal(&mut self) -> Result<()> {
        let current = self
            .controls
            .goal
            .borrow()
            .clone()
            .filter(|goal| !goal.armed());
        if current == self.goal_announced || self.depth > 0 {
            return Ok(());
        }
        let note = match current {
            Some(ref goal) => crate::goal::state_note(goal),
            None => crate::goal::end_note(self.goal_announced.as_deref().unwrap_or_default()),
        };
        self.push(json!({"role": "user", "content": note}))?;
        self.goal_announced = current;
        Ok(())
    }

    pub(super) fn peers_note(&mut self) -> Option<String> {
        let here = self.controls.here.as_ref().filter(|_| self.depth == 0)?;
        let peers = here.others();
        let pids: Vec<u32> = peers.iter().map(|e| e.pid).collect();
        if pids == self.peers_announced {
            return None;
        }
        self.peers_announced = pids;
        let shown = match peers.as_slice() {
            [] => {
                "No other killi session works in this repository now; told the agent.".to_string()
            }
            [one] => format!(
                "Session {} also works in this repository; told the agent to leave its changes alone.",
                one.pid
            ),
            many => format!(
                "{} other sessions also work in this repository; told the agent to leave their changes alone.",
                many.len()
            ),
        };
        (self.sink)(Event::Notice(shown));
        Some(live::tree_note(&peers, live::now()))
    }
}

pub(super) fn ends_unanswered(messages: &[Value]) -> bool {
    for message in messages.iter().rev() {
        if message["role"] != "user" {
            return message["role"] == "tool";
        }
        let summary = message["content"].as_str().is_some_and(|text| {
            text.starts_with(crate::session::COMPACTED_MARK)
                || text.starts_with(crate::session::KEPT_MARK)
        });
        if message["content"].is_array()
            || (!summary && !crate::session::user_prompts(std::slice::from_ref(message)).is_empty())
        {
            return true;
        }
    }
    false
}
