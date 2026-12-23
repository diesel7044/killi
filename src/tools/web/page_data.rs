use super::readable::plain;
use super::*;

const BODY_CAP: usize = 20_000;
const PIECE_MIN: usize = 60;
const PIECES_MAX: usize = 40;

pub(super) fn embedded(html: &str, url: &str) -> Option<String> {
    let mut pieces: Vec<String> = Vec::new();
    json_ld(html, &mut pieces);
    next_data(html, &mut pieces);
    next_flight(html, &mut pieces);
    nuxt(html, &mut pieces);
    noscript(html, &mut pieces);

    let title = meta(html, "og:title")
        .or_else(|| meta_name(html, "twitter:title"))
        .or_else(|| html_title(html));
    let description = meta(html, "og:description")
        .or_else(|| meta_name(html, "description"))
        .or_else(|| meta_name(html, "twitter:description"));

    let mut out = String::new();
    if let Some(title) = &title {
        out.push_str(&format!("# {title}\n\n"));
    }
    if let Some(description) = &description {
        out.push_str(description);
        out.push_str("\n\n");
    }
    let mut seen: Vec<String> = Vec::new();
    if let Some(title) = &title {
        seen.push(title.to_ascii_lowercase());
    }
    if let Some(description) = &description {
        seen.push(description.to_ascii_lowercase());
    }
    let mut total = out.len();
    let mut body_len = 0;
    for piece in pieces {
        let key = piece.to_ascii_lowercase();
        if seen.iter().any(|s| s == &key) {
            continue;
        }
        if total + piece.len() > BODY_CAP {
            break;
        }
        seen.push(key);
        total += piece.len() + 2;
        body_len += piece.len();
        out.push_str(&piece);
        out.push_str("\n\n");
    }
    if body_len == 0 && description.is_none() {
        return None;
    }
    let alternates = alternates(html, url);
    if !alternates.is_empty() {
        out.push_str("Also available: ");
        out.push_str(&alternates.join(", "));
        out.push('\n');
    }
    let out = out.trim().to_string();
    (!out.is_empty()).then_some(out)
}

fn push_piece(out: &mut Vec<String>, text: &str) {
    if out.len() >= PIECES_MAX {
        return;
    }
    let text = if text.contains('<') {
        plain(text)
    } else {
        decode(text)
    };
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.len() < PIECE_MIN {
        return;
    }
    if out.iter().any(|p| p == &text) {
        return;
    }
    out.push(text);
}

fn json_ld(html: &str, out: &mut Vec<String>) {
    let Ok(re) = Regex::new(
        r#"(?is)<script[^>]*type\s*=\s*["']application/ld\+json["'][^>]*>(.*?)</script>"#,
    ) else {
        return;
    };
    for capture in re.captures_iter(html) {
        let text = capture[1].trim().trim_end_matches(';');
        let Ok(value) = serde_json::from_str::<Value>(text) else {
            continue;
        };
        walk_ld(&value, out);
    }
}

fn walk_ld(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::Array(items) => {
            for item in items {
                walk_ld(item, out);
            }
        }
        Value::Object(map) => {
            let kind = map.get("@type").and_then(Value::as_str).unwrap_or("");
            let article = kind.contains("Article") || kind == "Report" || kind == "Posting";
            let body = map.get("articleBody").and_then(Value::as_str);
            if article || body.is_some() {
                if article && let Some(headline) = map.get("headline").and_then(Value::as_str) {
                    push_piece(out, headline);
                }
                if let Some(description) = map.get("description").and_then(Value::as_str) {
                    push_piece(out, description);
                }
                if let Some(body) = body {
                    push_piece(out, body);
                }
            }
            if let Some(graph) = map.get("@graph") {
                walk_ld(graph, out);
            }
        }
        _ => {}
    }
}

fn next_data(html: &str, out: &mut Vec<String>) {
    let Ok(re) =
        Regex::new(r#"(?is)<script[^>]*id\s*=\s*["']__NEXT_DATA__["'][^>]*>(.*?)</script>"#)
    else {
        return;
    };
    for capture in re.captures_iter(html) {
        let Ok(value) = serde_json::from_str::<Value>(&capture[1]) else {
            continue;
        };
        collect_text(&value, 0, out);
    }
}

const TEXT_KEYS: &[&str] = &[
    "articleBody",
    "body",
    "content",
    "text",
    "markdown",
    "html",
    "description",
    "summary",
    "excerpt",
    "title",
    "headline",
];

fn collect_text(value: &Value, depth: usize, out: &mut Vec<String>) {
    if depth > 8 || out.len() >= PIECES_MAX {
        return;
    }
    match value {
        Value::Object(map) => {
            for (key, value) in map {
                match value {
                    Value::String(text) => {
                        if TEXT_KEYS.contains(&key.as_str()) {
                            push_piece(out, text);
                        }
                    }
                    _ => collect_text(value, depth + 1, out),
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_text(item, depth + 1, out);
            }
        }
        _ => {}
    }
}

fn next_flight(html: &str, out: &mut Vec<String>) {
    let Ok(re) = Regex::new(r#"(?s)self\.__next_f\.push\(\[1,"((?:[^"\\]|\\.)*)"\]\)"#) else {
        return;
    };
    for capture in re.captures_iter(html) {
        let text = unescape(&capture[1]);
        for line in text.split('\n') {
            if line.len() >= PIECE_MIN {
                push_piece(out, line);
            }
        }
    }
}

fn nuxt(html: &str, out: &mut Vec<String>) {
    let Ok(re) = Regex::new(r#"(?s)(?:window\.)?__NUXT__\s*=\s*(.*?)</script>"#) else {
        return;
    };
    let literal = Regex::new(r#""((?:[^"\\]|\\.)*)""#).ok();
    for capture in re.captures_iter(html) {
        let Some(literal) = &literal else { return };
        for string in literal.captures_iter(&capture[1]) {
            let text = unescape(&string[1]);
            if text.len() >= PIECE_MIN && text.split_whitespace().count() >= 5 {
                push_piece(out, &text);
            }
        }
    }
}

fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('b') => out.push('\u{8}'),
            Some('f') => out.push('\u{c}'),
            Some('u') => {
                let hex: String = chars.by_ref().take(4).collect();
                if let Some(c) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                    out.push(c);
                }
            }
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

fn noscript(html: &str, out: &mut Vec<String>) {
    let Ok(re) = Regex::new(r"(?is)<noscript[^>]*>(.*?)</noscript>") else {
        return;
    };
    for capture in re.captures_iter(html) {
        let text = plain(&capture[1]);
        if text.len() >= 40 {
            push_piece(out, &text);
        }
    }
}

fn attributes(tag: &str) -> Vec<(String, String)> {
    let Ok(re) = Regex::new(r#"(?is)([a-z_:][a-z0-9_:.-]*)\s*=\s*("([^"]*)"|'([^']*)'|([^\s>]+))"#)
    else {
        return Vec::new();
    };
    re.captures_iter(tag)
        .map(|capture| {
            let value = capture
                .get(3)
                .or_else(|| capture.get(4))
                .or_else(|| capture.get(5))
                .map(|m| m.as_str())
                .unwrap_or("");
            (capture[1].to_ascii_lowercase(), value.to_string())
        })
        .collect()
}

fn meta(html: &str, property: &str) -> Option<String> {
    for tag in meta_tags(html) {
        let attrs = attributes(&tag);
        if attrs
            .iter()
            .find(|(name, _)| name == "property")
            .is_some_and(|(_, value)| value.eq_ignore_ascii_case(property))
            && let Some((_, content)) = attrs.iter().find(|(name, _)| name == "content")
        {
            let content = decode(content).trim().to_string();
            if !content.is_empty() {
                return Some(content);
            }
        }
    }
    None
}

fn meta_name(html: &str, name: &str) -> Option<String> {
    for tag in meta_tags(html) {
        let attrs = attributes(&tag);
        if attrs
            .iter()
            .any(|(key, value)| key == "name" && value.eq_ignore_ascii_case(name))
            && let Some((_, content)) = attrs.iter().find(|(key, _)| key == "content")
        {
            let content = decode(content).trim().to_string();
            if !content.is_empty() {
                return Some(content);
            }
        }
    }
    None
}

fn meta_tags(html: &str) -> Vec<String> {
    let Ok(re) = Regex::new(r"(?is)<meta\b[^>]*>") else {
        return Vec::new();
    };
    re.find_iter(html).map(|m| m.as_str().to_string()).collect()
}

fn attr<'a>(attrs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

fn alternates(html: &str, url: &str) -> Vec<String> {
    let Ok(re) = Regex::new(r"(?is)<link\b[^>]*>") else {
        return Vec::new();
    };
    let base = reqwest::Url::parse(url).ok();
    let mut out = Vec::new();
    for tag in re.find_iter(html) {
        let attrs = attributes(tag.as_str());
        let Some(rel) = attr(&attrs, "rel") else {
            continue;
        };
        let rel = rel.to_ascii_lowercase();
        let Some(href) = attr(&attrs, "href") else {
            continue;
        };
        let kind = attr(&attrs, "type").unwrap_or("").to_ascii_lowercase();
        let lower = href.to_ascii_lowercase();
        let interesting = rel.split_whitespace().any(|word| {
            word == "alternate"
                || word == "amphtml"
                || word == "feed"
                || word == "manifest"
                || word == "canonical"
        });
        if !interesting {
            continue;
        }
        let feed = kind.contains("rss")
            || kind.contains("atom")
            || kind.contains("markdown")
            || kind.contains("json")
            || kind.contains("xml")
            || [".rss", ".atom", ".xml", ".md", ".json"]
                .iter()
                .any(|end| lower.ends_with(*end));
        if !feed && rel != "amphtml" {
            continue;
        }
        let label = if rel == "amphtml" {
            "AMP"
        } else if kind.contains("markdown") {
            "Markdown"
        } else if kind.contains("atom") {
            "Atom"
        } else if kind.contains("json") {
            "JSON"
        } else {
            "Feed"
        };
        let link = base
            .as_ref()
            .and_then(|base| base.join(href).ok())
            .map(|joined| joined.to_string())
            .unwrap_or_else(|| href.to_string());
        let entry = format!("[{label}]({link})");
        if !out.contains(&entry) {
            out.push(entry);
        }
    }
    out
}
