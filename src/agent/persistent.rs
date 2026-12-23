use super::*;

pub(super) const DONE: &str = "<done/>";

pub(super) fn before_done(text: &str) -> Option<&str> {
    let body = text.trim_end();
    let start = body.rfind('\n').map_or(0, |at| at + 1);
    (body[start..].trim() == DONE).then(|| body[..start].trim_end())
}

pub(super) fn final_answer(
    last: String,
    held: String,
    mut continued: String,
    before: &str,
) -> String {
    if before.trim().is_empty() {
        return last;
    }
    continued.push_str(before);
    super::ending::answer(held, continued)
}

pub(super) struct DoneFilter {
    held: String,
    line_start: bool,
}

impl DoneFilter {
    pub(super) fn new() -> Self {
        Self {
            held: String::new(),
            line_start: true,
        }
    }

    pub(super) fn feed(&mut self, text: &str) -> String {
        self.held.push_str(text);
        let body = self.held.trim_end();
        let start = match body.rfind('\n') {
            Some(at) => Some(at + 1),
            None => self.line_start.then_some(0),
        };
        let cut = start
            .filter(|at| DONE.starts_with(body[*at..].trim()))
            .unwrap_or(self.held.len());
        let shown: String = self.held.drain(..cut).collect();
        if !shown.is_empty() {
            self.line_start = shown.ends_with('\n');
        }
        shown
    }

    pub(super) fn finish(&mut self) -> String {
        let held = std::mem::take(&mut self.held);
        self.line_start = true;
        if held.trim() == DONE {
            String::new()
        } else {
            held
        }
    }

    pub(super) fn reset(&mut self) {
        self.held.clear();
        self.line_start = true;
    }
}

fn has_tool(agent: &Agent, name: &str) -> bool {
    agent
        .tools
        .iter()
        .any(|tool| tool["function"]["name"] == name)
}

fn hhmm(at: Instant, utc: bool) -> String {
    let ahead = at.saturating_duration_since(Instant::now()).as_secs() as libc::time_t;
    let seconds = unsafe { libc::time(std::ptr::null_mut()) }.saturating_add(ahead);
    let mut parts: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: both calls write only to `parts` and take valid pointers to `seconds`.
    unsafe {
        if utc {
            libc::gmtime_r(&seconds, &mut parts);
        } else {
            libc::localtime_r(&seconds, &mut parts);
        }
    }
    format!("{:02}:{:02}", parts.tm_hour, parts.tm_min)
}

pub(super) fn deadline_text(deadline: Option<Instant>) -> String {
    match deadline {
        Some(at) => format!("{} local ({} UTC)", hhmm(at, false), hhmm(at, true)),
        None => "no time limit".to_string(),
    }
}

pub(super) const CIRCLES: &str = "thinking went in circles, asked for the answer";

pub(super) const MAX_NO_PROGRESS: u32 = 3;

pub(super) fn progress_call(call: &ToolCall, route: tools::route::Route, is_error: bool) -> bool {
    !is_error
        && !ending::bookkeeping(call)
        && !matches!(
            route,
            tools::route::Route::Read | tools::route::Route::Grep | tools::route::Route::Glob
        )
}

pub(super) fn start_note(agent: &Agent, goal: &str, deadline: Option<Instant>) -> String {
    let goal = crate::agent::neutralize_reminder_tags(goal);
    let asking = if has_tool(agent, tools::route::ASK_USER_QUESTION) {
        "ask with ask_user_question before doing it"
    } else {
        "say what you need before doing it"
    };
    format!(
        "<system-reminder>Work until done is on for the session goal: {goal}\nKeep working until it is \
         complete and verified: after you answer, you will be asked to continue. Verify that the \
         change took effect, close open loops, and follow up only within \
         the goal's scope. Anything that needs new authority or changes outside it: {asking}. \
         When nothing useful is left, reply with exactly {DONE} and nothing else. Deadline: {}. \
         Don't spend the whole budget re-reading your own answer.</system-reminder>",
        deadline_text(deadline)
    )
}

pub(super) fn continue_note(goal: &str, deadline: Option<Instant>) -> String {
    let goal = crate::agent::neutralize_reminder_tags(goal);
    format!(
        "<system-reminder>Continuing the session goal: {goal}\nThis is not a new user message. The goal \
         isn't finished yet. Verify what you did, close any open loop, and do the next useful \
         step within its scope. If nothing useful is left, reply with exactly {DONE} \
         and nothing else. Don't repeat your previous answer. Time left: {}.</system-reminder>",
        deadline_text(deadline)
    )
}

#[derive(Default)]
pub(super) struct ThinkingBrake {
    text: String,
    since_check: usize,
    fired: bool,
}

const BRAKE_PASSAGE: usize = 200;
const BRAKE_CAP: usize = 40_000;
const BRAKE_STEP: usize = 50;

impl ThinkingBrake {
    pub(super) fn feed(&mut self, delta: &str) -> bool {
        if self.fired || delta.is_empty() {
            return false;
        }
        let clean = normalize_thought(delta);
        if clean.is_empty() {
            return false;
        }
        self.text.push_str(&clean);
        self.since_check += clean.chars().count();
        if self.since_check < BRAKE_STEP {
            return false;
        }
        self.since_check = 0;
        let mut chars: Vec<char> = self.text.chars().collect();
        if chars.len() > BRAKE_CAP {
            chars.drain(..chars.len() - BRAKE_CAP);
            self.text = chars.iter().collect();
        }
        if chars.len() < BRAKE_PASSAGE * 3 {
            return false;
        }
        let tail: String = chars[chars.len() - BRAKE_PASSAGE..].iter().collect();
        if self.text.matches(&tail).count() >= 3 {
            self.fired = true;
            return true;
        }
        false
    }
}

fn normalize_thought(text: &str) -> String {
    let mut out = String::new();
    let mut space = false;
    for c in text.chars() {
        if c.is_alphanumeric() {
            if space && !out.is_empty() && !out.ends_with(' ') {
                out.push(' ');
            }
            for lower in c.to_lowercase() {
                out.push(lower);
            }
            space = false;
        } else {
            space = true;
        }
    }
    if !out.is_empty() && !out.ends_with(' ') {
        out.push(' ');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(pieces: &[&str]) -> String {
        let mut filter = DoneFilter::new();
        let mut shown: String = pieces.iter().map(|piece| filter.feed(piece)).collect();
        shown.push_str(&filter.finish());
        shown
    }

    #[test]
    fn the_done_line_never_reaches_the_screen_however_it_is_split() {
        assert_eq!(stream(&["<done/>"]), "");
        assert_eq!(stream(&["<", "do", "ne/", ">"]), "");
        assert_eq!(stream(&["  <done/>\n"]), "");
        assert_eq!(stream(&["Made it.\n", "<done", "/>"]), "Made it.\n");
        assert_eq!(stream(&["Made it.\n<done/>\n"]), "Made it.\n");
    }

    #[test]
    fn text_that_only_looks_like_the_done_line_is_shown_whole() {
        assert_eq!(
            stream(&["a <done/> in a sentence"]),
            "a <done/> in a sentence"
        );
        assert_eq!(stream(&["<", "div>"]), "<div>");
        assert_eq!(stream(&["x\n<done/> and more"]), "x\n<done/> and more");
        assert_eq!(stream(&["<done/>", "\nnot over"]), "<done/>\nnot over");
        assert_eq!(stream(&["plain"]), "plain");
    }

    #[test]
    fn only_a_last_line_that_is_the_done_line_ends_the_turn() {
        assert_eq!(before_done("<done/>"), Some(""));
        assert_eq!(before_done("Made it.\n<done/>\n"), Some("Made it."));
        assert_eq!(before_done("a <done/> here"), None);
        assert_eq!(before_done("<done/>\nmore"), None);
    }

    #[test]
    fn the_brake_fires_once_on_the_third_repeat_of_a_long_passage() {
        let passage = "a".repeat(210);
        let mut brake = ThinkingBrake::default();
        for _ in 0..2 {
            for piece in passage.as_bytes().chunks(40) {
                assert!(!brake.feed(core::str::from_utf8(piece).unwrap()));
            }
        }
        let mut fired = false;
        for piece in passage.as_bytes().chunks(40) {
            fired |= brake.feed(core::str::from_utf8(piece).unwrap());
        }
        assert!(fired);
        assert!(!brake.feed(&passage));
    }

    #[test]
    fn the_brake_normalizes_punctuation_and_needs_a_long_repeating_passage() {
        let mut brake = ThinkingBrake::default();
        let short = "tiny thought. ".repeat(3);
        for _ in 0..3 {
            assert!(!brake.feed(&short));
        }
        let mut brake = ThinkingBrake::default();
        let long = "Weighing the options, then checking the files. ".repeat(10);
        let loose = long.replace(['.', ','], " ");
        assert!(!brake.feed(&long));
        assert!(
            brake.feed(&loose),
            "punctuation does not hide the third pass"
        );
        assert!(!brake.feed(&long), "it fires only once");
    }

    #[test]
    fn the_brake_still_checks_after_a_long_multibyte_thought_fills_the_buffer() {
        let mut brake = ThinkingBrake::default();
        let filler: String = (0..10_000).map(|i| format!("ж{i} ")).collect();
        for piece in filler.chars().collect::<Vec<_>>().chunks(40) {
            assert!(!brake.feed(&piece.iter().collect::<String>()));
        }
        let passage = "е".repeat(210);
        let mut fired = false;
        for _ in 0..3 {
            for piece in passage.as_bytes().chunks(40) {
                fired |= brake.feed(core::str::from_utf8(piece).unwrap());
            }
        }
        assert!(fired);
        assert!(!brake.feed(&passage));
    }
}
