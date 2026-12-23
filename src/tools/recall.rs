use std::path::Path;

use serde_json::{Value, json};

use super::Output;

pub const RECALL: &str = "recall";

pub const DESCRIPTION: &str = "Read an earlier message in full from the session log by number; after compaction only the newest stay in context. `around` adds neighbours.";

pub fn definition() -> Value {
    super::tool(
        RECALL,
        DESCRIPTION,
        json!({"type": "object", "properties": {
            "message": {"type": "integer", "description": "Message number"},
            "around": {"type": "integer", "description": "Neighbours on each side"}
        }, "required": ["message"]}),
    )
}

pub fn run(log_path: &Path, args: &Value) -> Output {
    let Some(number) = super::uint(args, "message") else {
        return Output::error(
            "recall needs `message`, the number shown in the summary or killi's kept block.",
        );
    };
    let around = super::uint(args, "around").unwrap_or(0).min(20) as usize;
    match crate::session::recall(log_path, number, around) {
        Ok(text) => Output::ok(text).brief(format!("message #{number}")),
        Err(error) => Output::error(format!("{error:#}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_number_says_so() {
        let dir = crate::test_temp::TempDir::new("killi-recall-args");
        let out = run(&dir.join("nothing.jsonl"), &json!({}));
        assert!(out.is_error);
        assert!(out.text.contains("message"));
    }

    #[test]
    fn messages_are_read_by_number_with_neighbours() {
        let dir = crate::test_temp::TempDir::new("killi-recall-log");
        let log = dir.join("1-1.jsonl");
        let entries = [
            json!({"type": "message", "n": 1, "message": {"role": "system", "content": "sys"}}),
            json!({"type": "message", "n": 2, "message": {"role": "user", "content": "first"}}),
            json!({"type": "message", "n": 3, "message": {"role": "user", "content": "second"}}),
            json!({"type": "message", "n": 4, "message": {"role": "user", "content": "third"}}),
        ];
        std::fs::write(
            &log,
            entries.iter().map(|e| format!("{e}\n")).collect::<String>(),
        )
        .unwrap();
        let out = run(&log, &json!({"message": 3, "around": 1}));
        assert!(!out.is_error, "{}", out.text);
        assert!(out.text.contains("#2 user: first"));
        assert!(out.text.contains("#3 user: second"));
        assert!(out.text.contains("#4 user: third"));
        assert!(!out.text.contains("#1 system:"));
        let out = run(&log, &json!({"message": 99}));
        assert!(
            out.is_error && out.text.contains("from #1 to #4"),
            "{}",
            out.text
        );
    }
}
