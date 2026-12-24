use std::ops::Range;

pub(super) fn table_spans(text: &str) -> Vec<(String, Range<usize>)> {
    let mut spans = Vec::new();
    let mut open: Option<&'static str> = None;
    for (n, line) in text.lines().enumerate() {
        let mut rest = line;
        if let Some(delim) = open {
            let Some(at) = rest.find(delim) else {
                continue;
            };
            rest = &rest[at + delim.len()..];
        } else if let Some(name) = header_name(line) {
            spans.push((name, n..n));
            continue;
        }
        open = open_multi(rest);
    }
    let mut end = text.lines().count();
    for (_, span) in spans.iter_mut().rev() {
        span.end = end;
        end = span.start;
    }
    spans
}

fn header_name(line: &str) -> Option<String> {
    let trimmed = line.trim_start();
    let bytes = trimmed.as_bytes();
    if bytes.first() != Some(&b'[') {
        return None;
    }
    let array = bytes.get(1) == Some(&b'[');
    let mut quote = None;
    let mut close = None;
    for (i, &c) in bytes.iter().enumerate().skip(usize::from(array) + 1) {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == b'"' || c == b'\'' => quote = Some(c),
            None if c == b']' => {
                close = Some(i);
                break;
            }
            _ => {}
        }
    }
    let close = close?;
    let mut after = trimmed[close + 1..].trim_start();
    if array {
        after = after.strip_prefix(']')?.trim_start();
    }
    if !after.is_empty() && !after.starts_with('#') {
        return None;
    }
    let name = trimmed[usize::from(array) + 1..close].trim();
    (!name.is_empty()).then(|| name.to_string())
}

fn open_multi(line: &str) -> Option<&'static str> {
    let bytes = line.as_bytes();
    let mut single = None;
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        if let Some(quote) = single {
            if quote == b'"' && c == b'\\' {
                i += 1;
            } else if c == quote {
                single = None;
            }
        } else {
            match c {
                b'#' => return None,
                b'"' | b'\'' => {
                    if bytes.get(i + 1) == Some(&c) && bytes.get(i + 2) == Some(&c) {
                        let delim: &'static str = if c == b'"' { "\"\"\"" } else { "'''" };
                        match line[i + 3..].find(delim) {
                            Some(at) => i += at + 3,
                            None => return Some(delim),
                        }
                    } else {
                        single = Some(c);
                    }
                }
                _ => {}
            }
        }
        i += 1;
    }
    None
}

pub(super) fn table_of(spans: &[(String, Range<usize>)], line: usize) -> Option<&str> {
    spans
        .iter()
        .take_while(|(_, span)| span.start <= line)
        .last()
        .map(|(name, _)| name.as_str())
}

pub(super) fn line_key(line: &str) -> Option<&str> {
    let line = line.trim_start();
    if line.is_empty() || line.starts_with('#') || line.starts_with('[') {
        return None;
    }
    let (key, _) = line.split_once('=')?;
    let first = key.split('.').next()?.trim();
    Some(first.trim_matches(|c| c == '"' || c == '\''))
}

pub(super) fn sets_key(line: &str, key: &str) -> bool {
    line.strip_prefix(key).is_some_and(|rest| {
        rest.is_empty()
            || rest.starts_with('=')
            || rest.chars().next().is_some_and(char::is_whitespace)
    })
}

pub(super) fn is_array_header(line: &str) -> bool {
    line.trim_start().starts_with("[[") && header_name(line).is_some()
}

pub(super) fn array_header_name(line: &str) -> Option<String> {
    is_array_header(line).then(|| header_name(line)).flatten()
}

pub(super) fn is_header(line: &str) -> bool {
    header_name(line).is_some()
}

pub(super) fn comment_start(line: &str) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut quote: Option<u8> = None;
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        if let Some(q) = quote {
            if q == b'"' && c == b'\\' {
                i += 2;
                continue;
            }
            if c == q {
                quote = None;
            }
        } else {
            match c {
                b'"' | b'\'' => quote = Some(c),
                b'#' => return Some(i),
                _ => {}
            }
        }
        i += 1;
    }
    None
}

pub(super) fn statement_end(lines: &[&str], start: usize) -> usize {
    let mut buf = String::new();
    for (i, line) in lines.iter().enumerate().skip(start) {
        if i > start {
            if is_header(line) {
                return i;
            }
            buf.push('\n');
        }
        buf.push_str(line);
        if toml::from_str::<toml::Table>(&buf).is_ok() {
            return i + 1;
        }
    }
    lines.len()
}

pub(super) fn key_path_parts(table: Option<&str>, line: &str) -> Option<Vec<String>> {
    let line = line.trim_start();
    if line.is_empty() || line.starts_with('#') || line.starts_with('[') {
        return None;
    }
    let (key, _) = line.split_once('=')?;
    let key = key.trim();
    if key.is_empty() {
        return None;
    }
    let mut parts = match table {
        Some(table) => split_path(table),
        None => Vec::new(),
    };
    parts.extend(split_path(key));
    (!parts.is_empty()).then_some(parts)
}

pub(super) fn split_path(name: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let chars: Vec<char> = name.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if let Some(q) = quote {
            if c == q {
                quote = None;
            } else {
                cur.push(c);
            }
            i += 1;
            continue;
        }
        match c {
            '"' | '\'' => {
                quote = Some(c);
                i += 1;
            }
            '.' => {
                let part = cur.trim().to_string();
                if !part.is_empty() {
                    out.push(part);
                }
                cur.clear();
                i += 1;
            }
            _ => {
                cur.push(c);
                i += 1;
            }
        }
    }
    let part = cur.trim().to_string();
    if !part.is_empty() {
        out.push(part);
    }
    out
}

pub(super) fn path_belongs_to_route(parts: &[String], route: &str) -> bool {
    parts.len() >= 2 && parts[0] == "routes" && parts[1] == route
}

pub(super) fn path_is_delegation_agent(parts: &[String], route: &str) -> bool {
    parts.len() >= 3 && parts[0] == "delegation" && parts[1] == "agents" && parts[2] == route
}
