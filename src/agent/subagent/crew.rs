use std::collections::VecDeque;
use std::pin::Pin;
use std::task::{Context as TaskContext, Poll};

use super::*;

use crate::agent::background::Steer;

pub(in crate::agent) struct Child {
    pub(in crate::agent) agent: Agent,
    pub(in crate::agent) sent: String,
    pub(in crate::agent) route: Route,
    pub(in crate::agent) candidates: Vec<Rc<Client>>,
    pub(in crate::agent) private_data: bool,
    pub(in crate::agent) key: u64,
}

pub(in crate::agent) type Job = std::result::Result<Child, tools::Output>;

pub(in crate::agent) struct ChildDone {
    pub(in crate::agent) index: usize,
    pub(in crate::agent) output: tools::Output,
    pub(in crate::agent) stats: Option<Stats>,
    pub(in crate::agent) limited: Option<ErrorKind>,
    pub(in crate::agent) key: u64,
}

pub(in crate::agent) struct Children {
    pub(in crate::agent) outputs: Vec<tools::Output>,
    pub(in crate::agent) unrun: Vec<usize>,
}

pub(in crate::agent) struct Tagged {
    pub(in crate::agent) index: usize,
    fut: Pin<Box<dyn Future<Output = ChildDone>>>,
}

impl Future for Tagged {
    type Output = ChildDone;

    fn poll(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<ChildDone> {
        self.fut.as_mut().poll(cx)
    }
}

pub(in crate::agent) enum Unfinished {
    Started(Tagged),
    Waiting(Box<Job>),
}

pub(in crate::agent) struct Meta {
    pub(in crate::agent) route: Route,
    pub(in crate::agent) steer: Rc<RefCell<VecDeque<Steered>>>,

    pub(in crate::agent) log: String,

    pub(in crate::agent) sent: String,
}

pub(in crate::agent) type Results = Rc<RefCell<Vec<Option<tools::Output>>>>;

pub(in crate::agent) struct Crew {
    pending: VecDeque<(usize, Job)>,
    running: FuturesUnordered<Tagged>,
    limit: usize,
    limited: Option<(usize, ErrorKind)>,
    budget: Option<budget::Budget>,
    outputs: Results,
    pub(in crate::agent) meta: Vec<Option<Meta>>,

    parent: Rc<tools::Context>,
    key: Option<u64>,
    keys: Vec<u64>,
}

impl Crew {
    pub(in crate::agent) fn new(jobs: Vec<Job>, limit: usize, parent: Rc<tools::Context>) -> Self {
        let key = jobs.iter().find_map(|job| job.as_ref().ok().map(|c| c.key));
        let keys: Vec<u64> = jobs
            .iter()
            .map(|job| job.as_ref().map_or(0, |child| child.key))
            .collect();
        let cap = limit.min(crate::llm::pacer::parallel_limit(key.unwrap_or(0)));
        let budget = jobs.iter().find_map(|job| {
            let child = job.as_ref().ok()?;
            child.agent.budget.clone()
        });
        let meta = jobs
            .iter()
            .map(|job| {
                job.as_ref().ok().map(|child| Meta {
                    route: child.route.clone(),
                    steer: child.agent.controls.steer.clone(),
                    log: log_name(&child.agent),
                    sent: child.sent.clone(),
                })
            })
            .collect();
        let mut crew = Self {
            outputs: Rc::new(RefCell::new((0..jobs.len()).map(|_| None).collect())),
            pending: jobs.into_iter().enumerate().collect(),
            running: FuturesUnordered::new(),
            limit: cap.max(1),
            limited: None,
            budget,
            meta,
            parent,
            key,
            keys,
        };
        while crew.running.len() < crew.limit && crew.start_next() {}
        crew
    }

    fn start_next(&mut self) -> bool {
        if self
            .budget
            .as_ref()
            .and_then(budget::Budget::exhausted)
            .is_some()
        {
            return false;
        }
        let Some((index, job)) = self.pending.pop_front() else {
            return false;
        };
        self.running.push(tag(index, job, self.parent.clone()));
        true
    }

    pub(in crate::agent) async fn next(&mut self) -> Option<ChildDone> {
        let done = self.running.next().await?;
        if let Some(kind) = done.limited {
            crate::llm::pacer::parallel_rate_limited(done.key);
            if self.limited.is_none() {
                self.limited = Some((done.index, kind));
                let key = done.key;
                self.running = std::mem::take(&mut self.running)
                    .into_iter()
                    .filter(|tagged| self.keys.get(tagged.index) != Some(&key))
                    .collect();
            }
        } else {
            crate::llm::pacer::parallel_success(done.key, self.pending.len());
        }
        if self.limited.is_none()
            && self
                .budget
                .as_ref()
                .and_then(budget::Budget::exhausted)
                .is_none()
        {
            self.key = Some(done.key);
            let cap = self.limit.min(crate::llm::pacer::parallel_limit(done.key));
            while self.running.len() < cap && self.start_next() {}
        }
        Some(done)
    }

    pub(in crate::agent) fn done(&self) -> usize {
        self.outputs.borrow().iter().flatten().count()
    }

    pub(in crate::agent) fn results(&self) -> Results {
        self.outputs.clone()
    }

    pub(in crate::agent) fn store(&mut self, index: usize, output: tools::Output) {
        if let Some(slot) = self.outputs.borrow_mut().get_mut(index) {
            *slot = Some(output);
        }
    }

    pub(in crate::agent) fn finish(self) -> Children {
        let mut outputs = self.outputs.take();
        let mut unrun = Vec::new();
        let exhausted = self.budget.as_ref().and_then(budget::Budget::exhausted);
        let note = match (self.limited, exhausted) {
            (Some((hit, kind)), _) => Some(not_run_note(hit, kind)),
            (None, Some(reason)) => Some(format!(
                "Not run: {reason}, so this queued member was not started. Run the remaining work in a new turn."
            )),
            (None, None) => None,
        };
        if let Some(note) = note {
            for (index, slot) in outputs.iter_mut().enumerate() {
                if slot.is_none() {
                    unrun.push(index);
                    *slot = Some(tools::Output::error(note.clone()));
                }
            }
        }
        Children {
            outputs: outputs
                .into_iter()
                .map(|output| output.unwrap_or_else(|| tools::Output::error("No result.")))
                .collect(),
            unrun,
        }
    }

    pub(in crate::agent) fn split(self) -> (Vec<Option<tools::Output>>, Vec<(usize, Unfinished)>) {
        let mut unfinished: Vec<(usize, Unfinished)> = self
            .running
            .into_iter()
            .map(|tagged| (tagged.index, Unfinished::Started(tagged)))
            .collect();
        unfinished.extend(
            self.pending
                .into_iter()
                .map(|(index, job)| (index, Unfinished::Waiting(Box::new(job)))),
        );
        unfinished.sort_by_key(|(index, _)| *index);
        (self.outputs.take(), unfinished)
    }

    pub(in crate::agent) fn live_steers(&self) -> Vec<Steer> {
        let running = self.running.iter().map(|tagged| tagged.index);
        let waiting = self.pending.iter().map(|(index, _)| *index);
        running
            .chain(waiting)
            .filter_map(|index| {
                self.meta
                    .get(index)
                    .and_then(Option::as_ref)
                    .map(|meta| meta.steer.clone())
            })
            .collect()
    }
}

struct Running(Agent);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.count_cut_off();
        self.0.route.spent(&self.0.stats);
    }
}

pub(in crate::agent) fn tag(index: usize, job: Job, parent: Rc<tools::Context>) -> Tagged {
    Tagged {
        index,
        fut: Box::pin(run_child(index, job, parent)),
    }
}

pub(in crate::agent) fn add_stats(total: &mut Stats, stats: &Stats) {
    total.usage.prompt += stats.usage.prompt;
    total.usage.cached += stats.usage.cached;
    total.usage.completion += stats.usage.completion;
    total.usage.reasoning += stats.usage.reasoning;
    total.requests += stats.requests;
    total.tool_calls += stats.tool_calls;
}

struct Silence {
    last: Rc<Cell<Instant>>,
    running_tools: Rc<Cell<usize>>,
}

impl Silence {
    fn new() -> Self {
        Self {
            last: Rc::new(Cell::new(Instant::now())),
            running_tools: Rc::new(Cell::new(0)),
        }
    }

    fn wrap(&self, sink: Sink) -> Sink {
        let last = self.last.clone();
        let running = self.running_tools.clone();
        Rc::new(move |event| {
            match &event {
                Event::ToolStart { .. } => running.set(running.get() + 1),
                Event::ToolEnd { .. } => running.set(running.get().saturating_sub(1)),
                _ => {}
            }
            last.set(Instant::now());
            sink(event);
        })
    }

    fn reset(&self) {
        self.last.set(Instant::now());
        self.running_tools.set(0);
    }

    fn silent_for(&self, limit: Duration) -> bool {
        if self.running_tools.get() > 0 {
            self.last.set(Instant::now());
            return false;
        }
        self.last.get().elapsed() >= limit
    }
}

async fn run_until_silent(
    agent: &mut Agent,
    sent: &str,
    timeout: Duration,
    silence: &Silence,
) -> Option<std::result::Result<(String, Stop), anyhow::Error>> {
    let deadline = (!timeout.is_zero()).then(|| tokio::time::Instant::now() + timeout);
    let silence_limit = crate::delegation::silence_limit(&agent.client.model);
    let run = agent.run(sent, &[]);
    tokio::pin!(run);
    loop {
        let tick = match deadline {
            Some(deadline) => {
                let left = deadline.saturating_duration_since(tokio::time::Instant::now());
                if left.is_zero() {
                    return None;
                }
                left.min(Duration::from_secs(1))
            }
            None => Duration::from_secs(1),
        };
        tokio::select! {
            result = &mut run => return Some(result),
            _ = tokio::time::sleep(tick) => {
                if silence.silent_for(silence_limit) {
                    return None;
                }
            }
        }
    }
}

fn budget_stop(reason: budget::BudgetExhausted, text: &str) -> tools::Output {
    let mut message = format!("The subagent stopped because {reason}.");
    if !text.trim().is_empty() {
        message.push_str(&format!(" Partial report:\n{text}"));
    }
    tools::Output::error(message)
}

fn short_line(text: &str) -> String {
    let line = text.lines().next().unwrap_or("").trim();
    let mut out: String = line.chars().take(180).collect();
    if line.chars().count() > 180 {
        out.push_str("...");
    }
    out
}

fn tried_lines(tried: &[String]) -> String {
    tried
        .iter()
        .map(|line| format!("- {line}"))
        .collect::<Vec<_>>()
        .join("\n")
}

async fn run_child(index: usize, job: Job, parent: Rc<tools::Context>) -> ChildDone {
    let Child {
        agent,
        sent,
        candidates,
        private_data,
        key,
        ..
    } = match job {
        Ok(child) => child,
        Err(output) => {
            return ChildDone {
                index,
                output,
                stats: None,
                limited: None,
                key: 0,
            };
        }
    };
    let mut running = Running(agent);
    let agent = &mut running.0;
    let _global_slot = if agent.depth > 0 {
        match GlobalSlot::acquire(agent.settings.global_max_subagents).await {
            Ok(slot) => slot,
            Err(e) => {
                let output =
                    tools::Output::error(format!("Could not take a global worker slot: {e:#}"));
                return ChildDone {
                    index,
                    output,
                    stats: None,
                    limited: None,
                    key,
                };
            }
        }
    } else {
        None
    };
    let silence = Silence::new();
    agent.sink = silence.wrap(agent.sink.clone());
    (agent.sink)(Event::Started);
    let configured = agent.settings.subagent_timeout;
    let limit_for = |remaining: Option<Duration>| match remaining {
        Some(left) if configured.is_zero() => left,
        Some(left) => configured.min(left),
        None => configured,
    };
    let fallbacks: Vec<Rc<Client>> = candidates
        .into_iter()
        .skip(1)
        .filter(|client| !(private_data && client.model.public_only))
        .collect();
    let attempts = std::iter::once(None).chain(fallbacks.iter().cloned().map(Some));
    let mut tried: Vec<String> = Vec::new();
    let mut limit_failure: Option<ErrorKind> = None;
    let mut final_result: Option<std::result::Result<(String, Stop), anyhow::Error>> = None;
    for next_client in attempts {
        if let Some(client) = next_client {
            let _ = agent.switch_client((*client).clone());
            silence.reset();
        }
        let remaining = agent.budget.as_ref().and_then(budget::Budget::remaining);
        let budget_timeout =
            remaining.is_some_and(|left| configured.is_zero() || left <= configured);
        let limit = limit_for(remaining);
        let ran = if let Some(reason) = agent.budget.as_ref().and_then(budget::Budget::exhausted) {
            Some(Ok((String::new(), Stop::Budget(reason))))
        } else {
            run_until_silent(agent, &sent, limit, &silence).await
        };
        match ran {
            None if budget_timeout => {
                let reason = agent
                    .budget
                    .as_ref()
                    .and_then(budget::Budget::exhausted)
                    .unwrap_or(budget::BudgetExhausted::Time);
                final_result = Some(Ok((String::new(), Stop::Budget(reason))));
                break;
            }
            None => {
                let silence_limit = crate::delegation::silence_limit(&agent.client.model);
                let why = if silence.silent_for(silence_limit) {
                    format!("silent for {silence_limit:?} with no reply and no running tool")
                } else {
                    format!("timed out after {limit:?}")
                };
                let alias = agent.client.model.alias_with_key();
                agent.delegation.mark_failed(&alias, 60);
                tried.push(format!("{alias}: {why}"));
                limit_failure = None;
            }
            Some(Ok(result)) => {
                final_result = Some(Ok(result));
                break;
            }
            Some(Err(e)) => {
                if let Some(rest) = provider_fallback(&e) {
                    let alias = agent.client.model.alias_with_key();
                    agent.delegation.mark_failed(&alias, rest);
                    tried.push(format!("{alias}: {}", short_line(&format!("{e:#}"))));
                    limit_failure = provider_limit(&e);
                } else {
                    final_result = Some(Err(e));
                    break;
                }
            }
        }
        if let Some(next) = fallbacks.get(tried.len() - 1) {
            agent.note_for_next_prompt(format!(
                "The worker on {} was stopped ({}); this task now runs once on the next model of the route ({}).",
                agent.client.model.alias_with_key(),
                tried.last().map(String::as_str).unwrap_or_default(),
                next.model.alias_with_key()
            ));
        }
    }
    let (mut output, limited) = match final_result {
        Some(Ok((text, Stop::Budget(reason)))) => (budget_stop(reason, &text), None),
        Some(Ok((text, Stop::MaxTokens))) if !text.trim().is_empty() => (
            tools::Output::error(format!(
                "The worker's report was truncated (MaxTokens). Partial report:\n{text}"
            )),
            None,
        ),
        Some(Ok((text, Stop::StepLimit))) if !text.trim().is_empty() => (
            tools::Output::ok(format!("{text}\n\n(stopped at the step limit)")),
            None,
        ),
        Some(Ok((text, stop))) if !text.trim().is_empty() && stop != Stop::RepeatBreaker => {
            (tools::Output::ok(text), None)
        }
        Some(Ok((_, stop))) => (
            tools::Output::error(format!(
                "The worker stopped without a final report ({stop:?})."
            )),
            None,
        ),
        Some(Err(e)) => {
            let message = if tried.is_empty() {
                format!("The worker failed: {e:#}")
            } else {
                format!(
                    "The worker failed: {e:#}\nAlready tried:\n{}",
                    tried_lines(&tried)
                )
            };
            (tools::Output::error(message), None)
        }
        None => (
            tools::Output::error(format!(
                "The worker failed on every model tried ({} requests, {} tool calls):\n{}\nIt may have done work already; look at its log {} before trying again.",
                agent.stats.requests,
                agent.stats.tool_calls,
                tried_lines(&tried),
                log_name(agent),
            )),
            limit_failure,
        ),
    };
    if !Rc::ptr_eq(&agent.ctx, &parent) {
        let adopted = parent
            .tasks
            .borrow_mut()
            .adopt(&mut agent.ctx.tasks.borrow_mut());
        if !adopted.is_empty() {
            let list: Vec<String> = adopted
                .iter()
                .map(|(id, command)| format!("task {id} `{command}`"))
                .collect();
            output.text.push_str(&format!(
                "\n[It left running, now your background tasks: {}. task_output reads them, task_stop ends them.]",
                list.join(", ")
            ));
        }
    }
    (agent.sink)(Event::Finished {
        is_error: output.is_error,
    });

    ChildDone {
        index,
        output,
        stats: Some(std::mem::take(&mut agent.stats)),
        limited,
        key,
    }
}
