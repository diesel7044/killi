use super::super::*;

const SNAPSHOT_WORDS: [&str; 4] = ["chiaroscuro", "contrapposto", "illuminating", "perspective"];

const WORD_FRAMES: usize = 100;

pub(in crate::tui) fn snapshot_word(seq: usize, frame: usize) -> String {
    SNAPSHOT_WORDS[(seq + frame / WORD_FRAMES) % SNAPSHOT_WORDS.len()].to_string()
}

fn interrupt_hint(elapsed: Duration) -> String {
    format!(
        "{BOLD}{}{RESET} {FAINT}·{RESET} {LAGOON}Esc{RESET} {DIM}to interrupt{RESET}",
        clock(elapsed)
    )
}

pub(in crate::tui) fn snapshot_rows(
    seq: usize,
    frame: usize,
    elapsed: Duration,
    out: &str,
) -> Vec<String> {
    vec![format!(
        "{} {FAINT}·{RESET} {TOKENS}{out}{RESET} {FAINT}·{RESET} {}",
        banner::steady_island(frame, &snapshot_word(seq, frame)),
        interrupt_hint(elapsed)
    )]
}

pub(in crate::tui) fn working_rows(
    frame: usize,
    elapsed: Duration,
    action: &str,
    detail: &str,
    out: &str,
    width: usize,
) -> Vec<String> {
    let head = banner::working_island(frame, action);
    let tail = format!(
        " {FAINT}·{RESET} {TOKENS}{out}{RESET} {FAINT}·{RESET} {}",
        interrupt_hint(elapsed)
    );

    let room = width.saturating_sub(text::width(&head) + text::width(&tail));
    let detail = match (detail.is_empty(), room) {
        (false, 8..) => format!(" {}", clip(detail, room - 1)),
        _ => String::new(),
    };
    vec![format!("{head}{detail}{tail}")]
}

pub(in crate::tui) fn queued_row(queued: &str) -> String {
    format!(
        "{DIM}waiting: {}  (Up: edit, Ctrl+X: cancel){RESET}",
        text::sanitize(queued).replace('\n', " ")
    )
}

pub(in crate::tui) fn status_rows(
    alias: &str,
    model: &crate::config::ResolvedModel,
) -> Vec<String> {
    let row = model.room;
    let window = row.map(|r| r.window).or(model.context_window).unwrap_or(0);
    let learned = crate::config::learned::lookup(alias);
    let set = |key: &str| crate::config::has_setting(&format!("models.{alias}"), key);
    let window_source = if set("max_context_size") {
        "set by you"
    } else if learned.is_some_and(|n| n < window) {
        "learned from a refusal"
    } else if model.context_window.is_some() {
        "reported by the model"
    } else {
        "default"
    };
    let tokens = |n: u64| format!("{n} tokens");
    let thinking = match model.thinking_tokens {
        Some(n) => format!("{} · up to {} tokens", model.thinking.label(), n),
        None => format!("{} · provider's own level", model.thinking.label()),
    };
    let reply = model
        .reply_tokens
        .unwrap_or_else(|| model.max_output.unwrap_or((window / 8).min(32_000)));
    let reply_source = if set("reply_tokens") {
        "set by you"
    } else if model.max_output.is_some() {
        "reported by the model"
    } else {
        "default"
    };
    let key_name = model
        .keys
        .as_ref()
        .and_then(crate::config::KeyRing::current_label)
        .unwrap_or_else(|| "no key".to_string());
    let sessions = model
        .keys
        .as_ref()
        .and_then(crate::config::KeyRing::current_fingerprint)
        .and_then(|fp| {
            crate::live::key_counts()
                .get(&(model.provider.clone(), fp))
                .copied()
        })
        .unwrap_or(0);
    vec![
        format!(
            "  {} {BOLD}{}{RESET}",
            label("model"),
            text::sanitize_row(alias)
        ),
        format!(
            "  {} {} {DIM}{}{RESET}",
            label("window"),
            tokens(window),
            window_source
        ),
        format!(
            "  {} {} {DIM}{}{RESET}",
            label("compact"),
            row.map_or_else(|| "not set".to_string(), |r| tokens(r.compact_at)),
            set_source(set("compact_at"))
        ),
        format!("  {} {}", label("thinking"), thinking),
        format!(
            "  {} {} {DIM}{}{RESET}",
            label("reply"),
            tokens(reply),
            reply_source
        ),
        format!(
            "  {} {} {DIM}· {sessions} sessions{RESET}",
            label("key"),
            text::sanitize_row(&key_name)
        ),
    ]
}

fn set_source(set: bool) -> &'static str {
    if set { "set by you" } else { "default" }
}
