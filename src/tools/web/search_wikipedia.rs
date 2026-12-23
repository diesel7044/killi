use super::super::{Value, plain, truncate};
use super::Hit;

pub(super) fn language(query: &str) -> &'static str {
    for ch in query.chars() {
        let code = match ch as u32 {
            0x3040..=0x30FF => "ja",
            0xAC00..=0xD7AF | 0x1100..=0x11FF => "ko",
            0x4E00..=0x9FFF | 0x3400..=0x4DBF => "zh",
            0x0400..=0x04FF => "ru",
            0x0600..=0x06FF => "ar",
            0x0590..=0x05FF => "he",
            0x0900..=0x097F => "hi",
            0x0370..=0x03FF => "el",
            0x0E00..=0x0E7F => "th",
            _ => continue,
        };
        return code;
    }
    "en"
}

pub(super) fn article_url(language: &str, title: &str) -> String {
    let page = title.trim().replace(' ', "_");
    format!("https://{language}.wikipedia.org/wiki/{}", encode(&page))
}

fn encode(segment: &str) -> String {
    let mut out = String::new();
    for byte in segment.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'(' | b')' => {
                out.push(*byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

pub(super) fn hits(json: &Value, language: &str, limit: usize) -> Vec<Hit> {
    json["query"]["search"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let title = item["title"].as_str()?.trim();
            if title.is_empty() {
                return None;
            }
            let snippet = plain(item["snippet"].as_str().unwrap_or_default());
            Some(Hit {
                title: title.to_string(),
                url: article_url(language, title),
                snippet: truncate(&snippet, 400).to_string(),
            })
        })
        .take(limit)
        .collect()
}
