use super::*;
use std::collections::BTreeMap;

pub fn messages(log_path: &Path) -> Result<BTreeMap<u64, Value>> {
    let bytes =
        fs::read(log_path).with_context(|| format!("could not read {}", log_path.display()))?;
    let mut out = BTreeMap::new();
    let mut next = 1_u64;
    for chunk in bytes.split(|b| *b == b'\n') {
        if chunk.is_empty() {
            continue;
        }
        let Ok(line) = std::str::from_utf8(chunk) else {
            continue;
        };
        let Ok(entry) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        match entry["type"].as_str() {
            Some("message") => {
                let number = entry["n"].as_u64().unwrap_or(next);
                next = next.max(number.saturating_add(1));
                if let Some(message) = entry.get("message") {
                    out.insert(number, message.clone());
                }
            }
            Some("compaction") => {
                if let Some(list) = entry["messages"].as_array() {
                    let numbers = entry["message_numbers"].as_array();
                    for (index, message) in list.iter().enumerate() {
                        let number = numbers
                            .and_then(|array| array.get(index))
                            .and_then(Value::as_u64)
                            .unwrap_or(next);
                        next = next.max(number.saturating_add(1));
                        out.insert(number, message.clone());
                    }
                }
            }
            _ => {}
        }
    }
    Ok(out)
}

pub fn recall(log_path: &Path, number: u64, around: usize) -> Result<String> {
    let all = messages(log_path)?;
    let (Some(&first), Some(&last)) = (all.keys().next(), all.keys().next_back()) else {
        bail!("this session log holds no messages");
    };
    let lo = number.saturating_sub(around.min(20) as u64);
    let hi = number.saturating_add(around.min(20) as u64);
    let found: Vec<_> = all.range(lo..=hi).collect();
    if found.is_empty() {
        bail!(
            "message #{number} is not in this session log; its messages run from #{first} to #{last}"
        );
    }
    let mut out = String::new();
    for (n, message) in found {
        out.push_str(&format!(
            "#{n} {}: ",
            message["role"].as_str().unwrap_or_default()
        ));
        match &message["content"] {
            Value::String(text) => out.push_str(text),
            Value::Array(parts) => {
                for part in parts {
                    if part["type"] == "image_url" {
                        out.push_str("[image]");
                    } else if let Some(text) = part["text"].as_str() {
                        out.push_str(text);
                    }
                }
            }
            other => out.push_str(&other.to_string()),
        }
        out.push_str("\n\n");
    }
    Ok(out)
}
