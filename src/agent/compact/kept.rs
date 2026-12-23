use super::*;

use crate::config::room::Room;

pub(in crate::agent) fn pending_from(messages: &[Value]) -> Option<usize> {
    let mut at = None;
    let mut prompt = false;
    for (index, message) in messages.iter().enumerate().rev() {
        if message["role"] != "user" {
            break;
        }
        at = Some(index);
        let text = message["content"].as_str().unwrap_or_default();
        let summary = text.starts_with(crate::session::COMPACTED_MARK)
            || text.starts_with(crate::session::KEPT_MARK);
        if !summary
            && (message["content"].is_array()
                || !crate::session::user_prompts(std::slice::from_ref(message)).is_empty())
        {
            prompt = true;
        }
    }
    prompt.then_some(at?)
}

pub(in crate::agent) fn tail_start(messages: &[Value], budget: u64) -> Option<usize> {
    let pending = pending_from(messages);
    let pending_tokens = pending.map_or(0, |at| estimate_tokens(&messages[at..]));
    let oversized = pending.filter(|_| pending_tokens > budget);
    if !unanswered(messages).is_empty() {
        return oversized;
    }
    let newest = messages
        .iter()
        .rposition(|message| message["role"] == "assistant");
    let mut size = 0_u64;
    let mut start = None;
    for (index, message) in messages.iter().enumerate().skip(1).rev() {
        size = size.saturating_add(estimate_tokens(std::slice::from_ref(message)));
        if size > budget {
            break;
        }
        if message["role"] == "assistant" {
            start = Some(index);
        }
    }
    start.or(newest).or(oversized)
}

pub(super) fn without_bound_thinking(message: &Value, strip: bool) -> Value {
    let mut message = message.clone();
    if !strip {
        return message;
    }
    let Some(object) = message.as_object_mut() else {
        return message;
    };
    let emptied = object
        .get_mut("reasoning_items")
        .and_then(Value::as_array_mut)
        .is_some_and(|items| {
            items.retain(|item| {
                !matches!(
                    item["type"].as_str(),
                    Some("thinking" | "redacted_thinking")
                )
            });
            items.is_empty()
        });
    if emptied {
        object.remove("reasoning_items");
    }
    message
}

pub(in crate::agent) fn trim_summary_request(
    messages: &[Value],
    instruction: &Value,
    window: u64,
    summary_tokens: u64,
) -> Vec<Value> {
    let protect = pending_from(messages);
    let mut request = Vec::with_capacity(messages.len() + 1);
    for cut in (1..=messages.len()).rev() {
        if protect.is_some_and(|at| cut < at) {
            break;
        }
        let kept = &messages[..cut];
        if !unanswered(kept).is_empty() {
            continue;
        }
        request.clear();
        request.extend_from_slice(kept);
        request.push(instruction.clone());
        let need = estimate_tokens(&request)
            .saturating_add(summary_tokens)
            .saturating_add(64);
        if need <= window {
            return request;
        }
    }
    let mut fallback = vec![messages[0].clone()];
    if let Some(at) = protect {
        fallback.extend_from_slice(&messages[at..]);
    }
    fallback.push(instruction.clone());
    fallback
}

pub(in crate::agent) fn split_for_spill(text: &str, tokens: u64) -> (String, String) {
    let keep = (tokens.saturating_mul(2) as usize).max(64);
    let total = text.chars().count();
    if total <= keep {
        return (text.to_string(), String::new());
    }
    let head_chars = keep * 2 / 3;
    let tail_chars = keep - head_chars;
    let head: String = text.chars().take(head_chars).collect();
    let tail: String = text.chars().skip(total - tail_chars).collect();
    (head, tail)
}

pub(in crate::agent) fn estimate_text_tokens(text: &str) -> u64 {
    text.chars().count().div_ceil(2) as u64 + 4
}

#[allow(clippy::too_many_arguments)]
pub(in crate::agent) fn kept_block(
    old: &[(u64, Value)],
    skipped: &[(u64, Value)],
    room: Room,
    system_tokens: u64,
    summary_tokens: u64,
    tail_tokens: u64,
    tool_ends: &std::collections::HashMap<String, crate::session::ToolEnd>,
    state: &[String],
) -> Option<String> {
    let budget = room
        .after_compact_tokens
        .saturating_sub(system_tokens)
        .saturating_sub(summary_tokens)
        .saturating_sub(tail_tokens);
    let mut lines: Vec<(u64, String)> = Vec::new();
    const KEEP: u64 = u64::MAX;
    lines.push((
        KEEP,
        "The full text of any earlier message is in this session's log; read it with the `recall` tool: {\"message\": N} (optional \"around\": how many neighbours).".into(),
    ));

    let all: Vec<(u64, &Value)> = old
        .iter()
        .chain(skipped.iter())
        .map(|(n, m)| (*n, m))
        .collect();

    let mut users: Vec<(u64, String)> = Vec::new();
    for (n, message) in &all {
        if message["role"] == "user"
            && let Some(text) = message["content"].as_str()
        {
            users.extend(
                crate::session::text_prompts(text)
                    .into_iter()
                    .map(|prompt| (*n, prompt)),
            );
        }
    }
    let user_budget = room.user_tokens.min(budget);
    let mut full = Vec::new();
    let mut brief = Vec::new();
    let mut used = 0_u64;
    for (n, prompt) in users.iter().rev() {
        let size = estimate_text_tokens(prompt);
        if used.saturating_add(size) <= user_budget {
            used = used.saturating_add(size);
            full.push((*n, format!("<request>\n{prompt}\n</request>")));
        } else {
            let first = prompt.lines().next().unwrap_or("").trim();
            brief.push((
                *n,
                format!(
                    "#{n}: {} (read in full with recall {{\"message\": {n}}})",
                    truncate(first, 120)
                ),
            ));
        }
    }
    brief.sort_by_key(|(n, _)| *n);
    full.reverse();
    if !full.is_empty() || !brief.is_empty() {
        lines.push((KEEP, "The user's earlier messages:".into()));
        lines.extend(brief);
        lines.extend(full);
    }

    let results: std::collections::HashMap<&str, &str> = all
        .iter()
        .filter(|(_, m)| m["role"] == "tool")
        .filter_map(|(_, m)| Some((m["tool_call_id"].as_str()?, m["content"].as_str()?)))
        .collect();

    let mut files = Vec::new();
    let mut commands = Vec::new();
    let mut errors = Vec::new();
    for (n, message) in &all {
        for call in message["tool_calls"].as_array().into_iter().flatten() {
            let name = call["function"]["name"].as_str().unwrap_or_default();
            let id = call["id"].as_str().unwrap_or_default();
            let args: Value =
                serde_json::from_str(call["function"]["arguments"].as_str().unwrap_or_default())
                    .unwrap_or_default();
            match name {
                "read" | "write" | "edit" => {
                    let path = args["path"].as_str().unwrap_or_default();
                    files.push((*n, format!("#{n} {name} {path}")));
                }
                "bash" => {
                    let command = args["command"]
                        .as_str()
                        .unwrap_or_default()
                        .lines()
                        .next()
                        .unwrap_or_default();
                    let (exit, first) = match results.get(id) {
                        Some(text) => {
                            let exit = text
                                .lines()
                                .rev()
                                .find(|line| line.starts_with("[Command "))
                                .unwrap_or("[Command finished]")
                                .to_string();
                            let first = text
                                .lines()
                                .skip(usize::from(text.lines().next().is_some_and(is_label)))
                                .find(|line| {
                                    !line.trim().is_empty() && !line.starts_with("[Command ")
                                })
                                .unwrap_or("(no output)");
                            (exit, truncate(first, 160))
                        }
                        None => ("[Command unfinished]".into(), "(no result)"),
                    };
                    commands.push((
                        *n,
                        format!("#{n} bash {} | {exit} | {first}", truncate(command, 160)),
                    ));
                }
                _ => {}
            }
        }
        if message["role"] == "tool"
            && let Some(text) = message["content"].as_str()
        {
            let failed = tool_ends
                .get(message["tool_call_id"].as_str().unwrap_or_default())
                .is_some_and(|end| end.is_error)
                || text.starts_with("Error")
                || text.lines().rev().any(|line| {
                    line.starts_with("[Command exited with ") && !line.contains("exited with 0]")
                });
            if failed {
                errors.push((*n, format!("#{n} error: {}", truncate(text, 1_500))));
            }
        }
    }
    if !files.is_empty() {
        lines.push((KEEP, "Files read or changed:".into()));
        lines.extend(files);
    }
    if !commands.is_empty() {
        lines.push((KEEP, "Commands run:".into()));
        lines.extend(commands);
    }
    if !errors.is_empty() {
        lines.push((KEEP, "Exact errors:".into()));
        lines.extend(errors);
    }

    let skipped_listed: Vec<&(u64, Value)> = skipped
        .iter()
        .filter(|(_, message)| {
            !message["content"]
                .as_str()
                .is_some_and(|text| text.starts_with("<system-reminder>"))
        })
        .collect();
    if !skipped_listed.is_empty() {
        lines.push((KEEP, "Newest messages covered by the summary:".into()));
        for (n, message) in skipped_listed {
            let text = message["content"].as_str().unwrap_or("");
            let first = text.lines().next().unwrap_or("").trim();
            lines.push((
                *n,
                format!(
                    "#{n} {}: {} (read in full with recall {{\"message\": {n}}})",
                    message["role"].as_str().unwrap_or_default(),
                    truncate(first, 160)
                ),
            ));
        }
    }

    if !state.is_empty() {
        lines.push((KEEP, "Open tasks and background work:".into()));
        for item in state {
            lines.push((KEEP, item.clone()));
        }
    }

    let body_all = lines
        .iter()
        .map(|(_, line)| line.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let mut total = estimate_text_tokens(&body_all);
    while total > budget {
        let oldest = lines
            .iter()
            .enumerate()
            .filter(|(_, (n, _))| *n != KEEP)
            .min_by_key(|(_, (n, _))| *n)
            .map(|(at, _)| at);
        let Some(at) = oldest else {
            break;
        };
        total = total.saturating_sub((lines[at].1.chars().count() as u64).div_ceil(2));
        lines.remove(at);
    }
    let body = lines
        .iter()
        .map(|(_, line)| line.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let body = neutralize_reminder_tags(&body).into_owned();
    Some(format!(
        "{}\n\n{body}</system-reminder>",
        crate::session::KEPT_MARK
    ))
}

fn is_label(line: &str) -> bool {
    line.strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .is_some_and(|inside| inside.contains(" | "))
}

pub(in crate::agent) fn estimate_tokens(messages: &[Value]) -> u64 {
    messages.iter().fold(0_u64, |total, message| {
        total
            .saturating_add(estimate_chars(message).div_ceil(2))
            .saturating_add(4)
    })
}

fn estimate_chars(value: &Value) -> u64 {
    match value {
        Value::String(text) if text.starts_with("data:") && text.contains(";base64,") => {
            IMAGE_TOKEN_RESERVE * 2
        }
        Value::Array(values) => values.iter().fold(2, |total, value| {
            total
                .saturating_add(estimate_chars(value))
                .saturating_add(1)
        }),
        Value::Object(values) => values.iter().fold(2, |total, (key, value)| {
            total
                .saturating_add(key.chars().count() as u64)
                .saturating_add(4)
                .saturating_add(estimate_chars(value))
        }),
        other => other.to_string().chars().count() as u64,
    }
}
