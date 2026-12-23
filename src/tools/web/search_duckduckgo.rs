use super::super::{Regex, decode, plain, truncate};
use super::Hit;

pub(super) fn page(html: &str, limit: usize) -> Vec<Hit> {
    let (anchor, href, class) = (
        Regex::new(r"(?is)<a\b([^>]*)>(.*?)</a>").unwrap(),
        Regex::new(r#"(?i)\bhref\s*=\s*"([^"]*)""#).unwrap(),
        Regex::new(r#"(?i)\bclass\s*=\s*"([^"]*)""#).unwrap(),
    );
    let mut links: Vec<(String, String)> = Vec::new();
    let mut snippets: Vec<String> = Vec::new();
    for capture in anchor.captures_iter(html) {
        let attrs = &capture[1];
        let Some(kind) = class.captures(attrs) else {
            continue;
        };
        let kind = &kind[1];
        if kind.split_whitespace().any(|word| word == "result__a")
            && let Some(href) = href.captures(attrs).and_then(|h| target(&h[1]))
        {
            links.push((plain(&capture[2]), href));
        } else if kind
            .split_whitespace()
            .any(|word| word == "result__snippet")
        {
            snippets.push(plain(&capture[2]));
        }
    }
    links
        .into_iter()
        .take(limit)
        .enumerate()
        .map(|(n, (title, url))| Hit {
            title,
            url,
            snippet: truncate(snippets.get(n).map(String::as_str).unwrap_or_default(), 400)
                .to_string(),
        })
        .collect()
}

fn target(href: &str) -> Option<String> {
    let href = decode(href);
    if let Some((_, rest)) = href.split_once("uddg=") {
        let raw = rest.split('&').next().unwrap_or(rest);
        let url = unescape(&raw.replace('+', " "));
        return (!url.is_empty()).then_some(url);
    }
    if href.starts_with("http://") || href.starts_with("https://") {
        return Some(href);
    }
    href.strip_prefix("//")
        .map(|rest| format!("https://{rest}"))
}

fn unescape(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(byte) = u8::from_str_radix(hex, 16)
        {
            out.push(byte);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}
