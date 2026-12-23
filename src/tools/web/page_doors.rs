use super::readable::{plain, readable};
use super::*;

pub(super) struct Door {
    pub url: String,
    pub accept: Option<&'static str>,
    pub format: fn(&str) -> Option<String>,
}

type Rule = fn(&reqwest::Url) -> Option<Door>;

pub(super) const RULES: &[Rule] = &[
    github,
    hacker_news,
    stack_exchange,
    crates_io,
    npm,
    pypi,
    rfc_document,
];

pub(super) fn door(url: &str) -> Option<Door> {
    let parsed = reqwest::Url::parse(url).ok()?;
    RULES.iter().find_map(|rule| rule(&parsed))
}

fn text(body: &str) -> Option<String> {
    let body = body.trim_start_matches('\u{feff}').trim();
    if body.is_empty() {
        None
    } else {
        Some(body.to_string())
    }
}

fn github(url: &reqwest::Url) -> Option<Door> {
    if url.host_str()? != "github.com" {
        return None;
    }
    let parts: Vec<&str> = url
        .path_segments()?
        .filter(|part| !part.is_empty())
        .collect();
    let owner = *parts.first()?;
    let repo = *parts.get(1)?;
    let base = format!("https://api.github.com/repos/{owner}/{repo}");
    let door = |url: String, accept: &'static str, format: fn(&str) -> Option<String>| Door {
        url,
        accept: Some(accept),
        format,
    };
    match parts.get(2).copied() {
        Some("issues") | Some("pull") => {
            let number = parts.get(3)?;
            number.parse::<u64>().ok()?;
            Some(door(
                format!("{base}/issues/{number}"),
                "application/vnd.github+json",
                github_issue,
            ))
        }
        Some("releases") => match parts.get(3).copied() {
            Some("tag") => {
                let tag = parts.get(4)?;
                Some(door(
                    format!("{base}/releases/tags/{tag}"),
                    "application/vnd.github+json",
                    github_release,
                ))
            }
            Some("latest") | None => Some(door(
                format!("{base}/releases/latest"),
                "application/vnd.github+json",
                github_release,
            )),
            _ => None,
        },
        None => Some(door(
            format!("{base}/readme"),
            "application/vnd.github.raw",
            text,
        )),
        Some(_) => None,
    }
}

fn github_issue(body: &str) -> Option<String> {
    let value: Value = serde_json::from_str(body).ok()?;
    let title = value["title"].as_str()?;
    let kind = if value["pull_request"].is_object() {
        "Pull request"
    } else {
        "Issue"
    };
    let state = value["state"].as_str().unwrap_or("");
    let user = value["user"]["login"].as_str().unwrap_or("");
    let mut out = format!("# {title}\n\n{kind} {state} by {user}\n");
    if let Some(created) = value["created_at"].as_str() {
        out.push_str(&format!("Created {created}\n"));
    }
    if let Some(body) = value["body"].as_str().filter(|b| !b.trim().is_empty()) {
        out.push('\n');
        out.push_str(body);
        out.push('\n');
    }
    Some(out)
}

fn github_release(body: &str) -> Option<String> {
    let value: Value = serde_json::from_str(body).ok()?;
    let tag = value["tag_name"].as_str()?;
    let name = value["name"].as_str().unwrap_or(tag);
    let mut out = format!("# {name} ({tag})\n");
    if let Some(published) = value["published_at"].as_str() {
        out.push_str(&format!("Published {published}\n"));
    }
    if let Some(body) = value["body"].as_str().filter(|b| !b.trim().is_empty()) {
        out.push('\n');
        out.push_str(body);
        out.push('\n');
    }
    Some(out)
}

fn hacker_news(url: &reqwest::Url) -> Option<Door> {
    if url.host_str()? != "news.ycombinator.com" {
        return None;
    }
    let id = url
        .query_pairs()
        .find(|(key, _)| &**key == "id")
        .map(|(_, value)| value.to_string())?;
    if !id.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some(Door {
        url: format!("https://hn.algolia.com/api/v1/items/{id}"),
        accept: None,
        format: hn_item,
    })
}

fn hn_item(body: &str) -> Option<String> {
    let value: Value = serde_json::from_str(body).ok()?;
    let mut out = String::new();
    if let Some(title) = value["title"].as_str() {
        out.push_str(&format!("# {title}\n\n"));
    }
    if let Some(link) = value["url"].as_str() {
        out.push_str(&format!("{link}\n\n"));
    }
    hn_walk(&value, 0, &mut out);
    Some(out)
}

fn hn_walk(value: &Value, depth: usize, out: &mut String) {
    if out.len() > 50_000 || depth > 12 {
        return;
    }
    if let Some(text) = value["text"].as_str() {
        let text = plain(text);
        if !text.is_empty() {
            let author = value["author"].as_str().unwrap_or("");
            out.push_str(&format!("{}- {author}: {text}\n", "  ".repeat(depth)));
        }
    }
    if let Some(children) = value["children"].as_array() {
        for child in children {
            hn_walk(child, depth + 1, out);
        }
    }
}

fn stack_exchange(url: &reqwest::Url) -> Option<Door> {
    let site = match url.host_str()? {
        "stackoverflow.com" => "stackoverflow",
        "superuser.com" => "superuser",
        "serverfault.com" => "serverfault",
        "askubuntu.com" => "askubuntu",
        "math.stackexchange.com" => "math",
        "softwareengineering.stackexchange.com" => "softwareengineering",
        "unix.stackexchange.com" => "unix",
        _ => return None,
    };
    let parts: Vec<&str> = url
        .path_segments()?
        .filter(|part| !part.is_empty())
        .collect();
    if *parts.first()? != "questions" {
        return None;
    }
    let id = parts.get(1)?;
    if !id.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some(Door {
        url: format!(
            "https://api.stackexchange.com/2.3/questions/{id}?site={site}&filter=withbody"
        ),
        accept: None,
        format: stack_question,
    })
}

fn stack_question(body: &str) -> Option<String> {
    let value: Value = serde_json::from_str(body).ok()?;
    let item = value["items"].as_array()?.first()?;
    let title = item["title"].as_str()?;
    let owner = item["owner"]["display_name"].as_str().unwrap_or("");
    let score = item["score"].as_i64().unwrap_or(0);
    let link = item["link"].as_str().unwrap_or("");
    let mut out = format!("# {title}\n\nAsked by {owner}, score {score}");
    if !link.is_empty() {
        out.push_str(&format!(", {link}"));
    }
    out.push('\n');
    if let Some(html) = item["body"].as_str() {
        let text = readable(html, link).unwrap_or_else(|| plain(html));
        out.push('\n');
        out.push_str(text.trim());
        out.push('\n');
    }
    Some(out)
}

fn crates_io(url: &reqwest::Url) -> Option<Door> {
    if url.host_str()? != "crates.io" {
        return None;
    }
    let name = url.path().strip_prefix("/crates/")?.split('/').next()?;
    if name.is_empty() {
        return None;
    }
    Some(Door {
        url: format!("https://crates.io/api/v1/crates/{name}"),
        accept: None,
        format: crate_text,
    })
}

fn crate_text(body: &str) -> Option<String> {
    let value: Value = serde_json::from_str(body).ok()?;
    let krate = &value["crate"];
    let name = krate["name"].as_str()?;
    let mut out = format!("# {name}\n\n");
    if let Some(version) = krate["max_version"].as_str() {
        out.push_str(&format!("Version {version}\n"));
    }
    if let Some(description) = krate["description"].as_str() {
        out.push_str(&format!("\n{description}\n"));
    }
    for (label, key) in [
        ("Homepage", "homepage"),
        ("Repository", "repository"),
        ("Documentation", "documentation"),
    ] {
        if let Some(link) = krate[key].as_str() {
            out.push_str(&format!("{label}: {link}\n"));
        }
    }
    Some(out)
}

fn npm(url: &reqwest::Url) -> Option<Door> {
    if url.host_str()? != "www.npmjs.com" {
        return None;
    }
    let name = url.path().strip_prefix("/package/")?;
    if name.is_empty() {
        return None;
    }
    Some(Door {
        url: format!("https://registry.npmjs.org/{name}/latest"),
        accept: None,
        format: npm_text,
    })
}

fn npm_text(body: &str) -> Option<String> {
    let value: Value = serde_json::from_str(body).ok()?;
    let name = value["name"].as_str()?;
    let mut out = format!("# {name}\n\n");
    if let Some(version) = value["version"].as_str() {
        out.push_str(&format!("Version {version}\n"));
    }
    if let Some(description) = value["description"].as_str() {
        out.push_str(&format!("\n{description}\n"));
    }
    if let Some(homepage) = value["homepage"].as_str() {
        out.push_str(&format!("Homepage: {homepage}\n"));
    }
    if let Some(readme) = value["readme"].as_str().filter(|r| !r.trim().is_empty()) {
        out.push('\n');
        out.push_str(readme);
        out.push('\n');
    }
    Some(out)
}

fn pypi(url: &reqwest::Url) -> Option<Door> {
    if url.host_str()? != "pypi.org" {
        return None;
    }
    let name = url.path().strip_prefix("/project/")?.split('/').next()?;
    if name.is_empty() {
        return None;
    }
    Some(Door {
        url: format!("https://pypi.org/pypi/{name}/json"),
        accept: None,
        format: pypi_text,
    })
}

fn pypi_text(body: &str) -> Option<String> {
    let value: Value = serde_json::from_str(body).ok()?;
    let info = &value["info"];
    let name = info["name"].as_str()?;
    let mut out = format!("# {name}\n\n");
    if let Some(version) = info["version"].as_str() {
        out.push_str(&format!("Version {version}\n"));
    }
    if let Some(summary) = info["summary"].as_str() {
        out.push_str(&format!("\n{summary}\n"));
    }
    if let Some(home) = info["home_page"].as_str().filter(|h| !h.is_empty()) {
        out.push_str(&format!("Homepage: {home}\n"));
    }
    if let Some(description) = info["description"].as_str() {
        out.push_str(&format!("\n{}\n", truncate(description, 20_000)));
    }
    Some(out)
}

fn rfc_document(url: &reqwest::Url) -> Option<Door> {
    let number = match url.host_str()? {
        "www.rfc-editor.org" => url.path().strip_prefix("/rfc/rfc")?.strip_suffix(".txt")?,
        "datatracker.ietf.org" => url.path().strip_prefix("/doc/rfc")?.trim_end_matches('/'),
        _ => return None,
    };
    if number.is_empty() || !number.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some(Door {
        url: format!("https://www.rfc-editor.org/rfc/rfc{number}.txt"),
        accept: None,
        format: text,
    })
}
