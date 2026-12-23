use super::*;

const TODOS_UPDATED: &str = "Task list updated:";

pub(super) fn logged_cwd(log: &Path) -> Option<PathBuf> {
    let bytes = std::fs::read(log).ok()?;
    let mut found = None;
    for chunk in bytes.split(|b| *b == b'\n') {
        if chunk.is_empty() {
            continue;
        }
        let Ok(entry) = serde_json::from_str::<Value>(std::str::from_utf8(chunk).ok()?) else {
            continue;
        };
        let kind = entry["type"].as_str();
        let wanted = kind == Some("cwd") || (kind == Some("session") && found.is_none());
        if wanted && let Some(cwd) = entry["cwd"].as_str().filter(|cwd| !cwd.is_empty()) {
            found = Some(PathBuf::from(cwd));
        }
    }
    found
}

impl Agent {
    pub(super) fn restore_todos(&mut self, messages: &[Value], kept: Option<&Value>) {
        self.todos = todos_from(messages)
            .or_else(|| kept.and_then(|todos| serde_json::from_value(todos.clone()).ok()))
            .unwrap_or_default();
        if !self.todos.is_empty() {
            (self.sink)(Event::Todos(self.todos.clone()));
        }
    }
}

fn todos_from(messages: &[Value]) -> Option<Vec<Todo>> {
    let updated = |id: &str| {
        messages.iter().any(|message| {
            message["role"] == "tool"
                && message["tool_call_id"] == id
                && message["content"]
                    .as_str()
                    .is_some_and(|text| text.starts_with(TODOS_UPDATED))
        })
    };
    messages
        .iter()
        .rev()
        .filter(|message| message["role"] == "assistant")
        .flat_map(|message| message["tool_calls"].as_array().into_iter().flatten().rev())
        .filter(|call| call["function"]["name"] == "todo_write")
        .find_map(|call| {
            let id = call["id"].as_str()?;
            if !updated(id) {
                return None;
            }
            let args: Value = serde_json::from_str(call["function"]["arguments"].as_str()?).ok()?;
            serde_json::from_value(args["todos"].clone()).ok()
        })
}
