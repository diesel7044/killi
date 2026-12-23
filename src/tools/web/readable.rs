use super::*;

const VOID: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

pub(super) fn html_title(html: &str) -> Option<String> {
    let title = Regex::new(r"(?is)<title[^>]*>(.*?)</title>").unwrap();
    title
        .captures(html)
        .map(|c| plain(&c[1]))
        .filter(|t| !t.is_empty())
}

pub(super) async fn extract(html: String, url: String) -> Option<String> {
    tokio::task::spawn_blocking(move || readable(&html, &url))
        .await
        .ok()
        .flatten()
}

pub(super) fn plain(fragment: &str) -> String {
    let comments = Regex::new(r"(?s)<!--.*?-->")
        .unwrap()
        .replace_all(fragment, "");
    let tags = Regex::new(r"(?s)<[^>]*>")
        .unwrap()
        .replace_all(&comments, "");
    decode(&tags)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub(super) fn decode(text: &str) -> String {
    text.replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#x27;", "'")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

pub(super) fn readable(html: &str, url: &str) -> Option<String> {
    let cleaned = clean(html);
    let config = Config {
        text_mode: TextMode::Markdown,
        char_threshold: 140,
        ..Default::default()
    };
    let article = Readability::new(cleaned.as_str(), Some(url), Some(config))
        .ok()?
        .parse()
        .ok()?;

    let body = article.text_content.trim().to_string();
    if body.is_empty() {
        return None;
    }
    let mut text = if article.title.is_empty() {
        body
    } else {
        format!("# {}\n\n{body}", article.title.trim())
    };
    let comments = comments(&cleaned);
    if comments.len() >= 3 && text.len() < 20_000 {
        let fresh: Vec<String> = comments
            .into_iter()
            .filter(|comment| !text.contains(comment.as_str()))
            .collect();
        if !fresh.is_empty() {
            text.push_str("\n\n## Comments\n\n");
            for comment in fresh {
                text.push_str(&comment);
                text.push_str("\n\n");
            }
        }
    }
    if text.len() < MIN_READABLE * 10 {
        let links = page_links(html, url);
        if !links.is_empty() {
            text.push_str("\n\nLinks on this page:\n");
            text.push_str(&links.join("\n"));
        }
    }
    Some(text)
}

fn clean(html: &str) -> String {
    let comments = Regex::new(r"(?s)<!--.*?-->").unwrap();
    let html = comments.replace_all(html, "");
    let found = elements(&html, boilerplate);
    remove_ranges(&html, found)
}

fn boilerplate(tag: &str) -> bool {
    let lower = tag.to_ascii_lowercase();
    let name = element_name(&lower);
    matches!(name, "nav" | "footer")
        || [
            "cookie",
            "consent",
            "gdpr",
            "newsletter",
            "paywall",
            "subscribe",
        ]
        .iter()
        .any(|word| lower.contains(word))
}

fn comments(html: &str) -> Vec<String> {
    let found = elements(html, |tag| {
        let lower = tag.to_ascii_lowercase();
        ["comment", "reply", "comtr"]
            .iter()
            .any(|word| lower.contains(word))
    });
    let inner: Vec<&Element> = found
        .iter()
        .filter(|element| {
            !found
                .iter()
                .any(|other| other.start > element.start && other.end <= element.end)
        })
        .collect();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut out = Vec::new();
    let mut total = 0;
    for element in inner {
        let text = plain(&html[element.content_start..element.content_end]);
        if text.len() < 20 || !seen.insert(text.clone()) {
            continue;
        }
        total += text.len();
        out.push(text);
        if out.len() >= 20 || total > 20_000 {
            break;
        }
    }
    out
}

struct Element {
    start: usize,
    content_start: usize,
    content_end: usize,
    end: usize,
}

fn elements(html: &str, interesting: impl Fn(&str) -> bool) -> Vec<Element> {
    let Ok(re) = Regex::new(r#"(?is)<(/?)([a-z][a-z0-9:-]*)((?:[^>"']|"[^"]*"|'[^']*')*)>"#) else {
        return Vec::new();
    };
    let mut stack: Vec<(String, usize, usize, bool)> = Vec::new();
    let mut found = Vec::new();
    for capture in re.captures_iter(html) {
        let whole = capture.get(0).unwrap();
        let name = capture[2].to_ascii_lowercase();
        if &capture[1] == "/" {
            let Some(position) = stack.iter().rposition(|(open, ..)| open == &name) else {
                continue;
            };
            for (_, start, open_end, keep) in stack.split_off(position) {
                if keep {
                    found.push(Element {
                        start,
                        content_start: open_end,
                        content_end: whole.start(),
                        end: whole.end(),
                    });
                }
            }
        } else if !VOID.contains(&name.as_str()) {
            let keep = interesting(whole.as_str());
            stack.push((name, whole.start(), whole.end(), keep));
        }
    }
    found.sort_by_key(|element| element.start);
    found
}

fn remove_ranges(html: &str, ranges: Vec<Element>) -> String {
    let mut out = String::with_capacity(html.len());
    let mut at = 0;
    for element in ranges {
        if element.start < at {
            continue;
        }
        out.push_str(&html[at..element.start]);
        at = element.end;
    }
    out.push_str(&html[at..]);
    out
}

fn element_name(tag: &str) -> &str {
    let rest = tag.strip_prefix("</").or_else(|| tag.strip_prefix('<'));
    let Some(rest) = rest else {
        return "";
    };
    let end = rest
        .find(|c: char| !c.is_ascii_alphanumeric() && c != '-')
        .unwrap_or(rest.len());
    &rest[..end]
}

fn page_links(html: &str, base: &str) -> Vec<String> {
    let anchor = Regex::new(r#"(?is)<a\s[^>]*href\s*=\s*"([^"]+)"[^>]*>(.*?)</a>"#).unwrap();
    let base = reqwest::Url::parse(base).ok();
    let mut seen = std::collections::HashSet::new();
    let mut links = Vec::new();
    for capture in anchor.captures_iter(html) {
        let href = capture[1].trim();
        if href.is_empty()
            || href.starts_with('#')
            || href.starts_with("javascript:")
            || href.starts_with("mailto:")
            || href.starts_with("tel:")
        {
            continue;
        }
        let Some(base) = &base else { break };
        let Ok(absolute) = base.join(href) else {
            continue;
        };
        let absolute = absolute.to_string();
        if !seen.insert(absolute.clone()) {
            continue;
        }
        let label = plain(&capture[2]);
        let label = if label.is_empty() {
            absolute.clone()
        } else {
            truncate(&label, 80).to_string()
        };
        links.push(format!("- [{label}]({absolute})"));
        if links.len() >= 60 {
            break;
        }
    }
    links
}
