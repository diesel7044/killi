use std::fs;
use std::path::Path;

use anyhow::{Context, Result, bail};

use super::text::{sets_key, table_of, table_spans};
use crate::config::Config;

pub(crate) fn set_default_model(path: &Path, alias: &str) -> Result<()> {
    let text =
        fs::read_to_string(path).with_context(|| format!("could not read {}", path.display()))?;
    let line = format!("default_model = {}", toml::Value::String(alias.to_string()));
    let spans = table_spans(&text);
    let mut out: Vec<String> = Vec::new();
    let mut written = false;
    for (n, text_line) in text.lines().enumerate() {
        let before_tables = spans.first().is_none_or(|(_, span)| n < span.start);
        if before_tables && !written && text_line.trim().starts_with("default_model") {
            out.push(line.clone());
            written = true;
            continue;
        }
        out.push(text_line.to_string());
    }
    if !written {
        out.insert(0, line);
    }
    let new = format!("{}\n", out.join("\n"));
    toml::from_str::<Config>(&new).context("setting the default model would break the config")?;
    crate::fs_atomic::write(path, new.as_bytes(), None)
        .with_context(|| format!("could not write {}", path.display()))
}

pub fn set_backup_model(path: &Path, alias: Option<&str>) -> Result<()> {
    set_top_string(path, "backup_model", alias)
}

pub fn set_advisor_model(path: &Path, alias: Option<&str>) -> Result<()> {
    set_top_string(path, "advisor_model", alias)
}

fn set_top_string(path: &Path, key: &str, value: Option<&str>) -> Result<()> {
    let text =
        fs::read_to_string(path).with_context(|| format!("could not read {}", path.display()))?;
    let line = value.map(|value| format!("{key} = {}", toml::Value::String(value.to_string())));
    let spans = table_spans(&text);
    let mut out: Vec<String> = Vec::new();
    let mut written = false;
    for (n, text_line) in text.lines().enumerate() {
        let before_tables = spans.first().is_none_or(|(_, span)| n < span.start);
        if before_tables && sets_key(text_line.trim(), key) {
            if !written && let Some(line) = &line {
                out.push(line.clone());
                written = true;
            }
            continue;
        }
        out.push(text_line.to_string());
    }
    if !written && let Some(line) = line {
        out.insert(0, line);
    }
    let new = format!("{}\n", out.join("\n"));
    toml::from_str::<Config>(&new)
        .with_context(|| format!("setting `{key}` would break the config"))?;
    crate::fs_atomic::write(path, new.as_bytes(), None)
        .with_context(|| format!("could not write {}", path.display()))
}

pub(crate) fn with_model_field(
    text: &str,
    alias: &str,
    key: &str,
    value: toml::Value,
) -> Result<String> {
    let line = format!("{key} = {value}");
    let spans = table_spans(text);
    let lines: Vec<&str> = text.lines().collect();
    let mut out: Vec<String> = Vec::new();
    let mut written = false;
    let mut n = 0;
    while n < lines.len() {
        let text_line = lines[n];
        let in_table = table_of(&spans, n).is_some_and(|name| is_model_table(name, alias));
        if in_table && sets_key(text_line.trim(), key) {
            if !written {
                out.push(line.clone());
                written = true;
            }
            n = assignment_end(&lines, n);
            continue;
        }
        out.push(text_line.to_string());
        n += 1;
    }
    if !written {
        let Some((_, span)) = spans.iter().find(|(name, _)| is_model_table(name, alias)) else {
            return Ok(text.to_string());
        };
        out.insert(span.start + 1, line);
    }
    let mut new = out.join("\n");
    if text.ends_with('\n') {
        new.push('\n');
    }
    toml::from_str::<Config>(&new).context("updating a model would break the config")?;
    Ok(new)
}

fn assignment_end(lines: &[&str], start: usize) -> usize {
    let mut square = 0_i32;
    let mut curly = 0_i32;
    let mut quote = None;
    let mut escaped = false;
    for (n, line) in lines.iter().enumerate().skip(start) {
        let value = if n == start {
            line.split_once('=').map_or("", |(_, value)| value)
        } else {
            line
        };
        for c in value.chars() {
            if let Some(active) = quote {
                if escaped {
                    escaped = false;
                } else if active == '"' && c == '\\' {
                    escaped = true;
                } else if c == active {
                    quote = None;
                }
                continue;
            }
            match c {
                '#' => break,
                '"' | '\'' => quote = Some(c),
                '[' => square += 1,
                ']' => square -= 1,
                '{' => curly += 1,
                '}' => curly -= 1,
                _ => {}
            }
        }
        if square == 0 && curly == 0 && quote.is_none() {
            return n + 1;
        }
    }
    start + 1
}

pub fn set_model_effort(path: &Path, alias: &str, effort: &str) -> Result<()> {
    let text =
        fs::read_to_string(path).with_context(|| format!("could not read {}", path.display()))?;
    let line = format!(
        "default_effort = {}",
        toml::Value::String(effort.to_string())
    );
    let spans = table_spans(&text);
    let mut out: Vec<String> = Vec::new();
    let mut written = false;
    for (n, text_line) in text.lines().enumerate() {
        let in_table = table_of(&spans, n).is_some_and(|name| is_model_table(name, alias));
        if in_table && text_line.trim().starts_with("default_effort") {
            if !written {
                out.push(line.clone());
                written = true;
            }
            continue;
        }
        out.push(text_line.to_string());
    }
    if !written {
        let Some((_, span)) = spans.iter().find(|(name, _)| is_model_table(name, alias)) else {
            bail!(
                "no [models.\"{alias}\"] table in {} to set the effort in",
                path.display()
            )
        };
        out.insert(span.start + 1, line);
    }
    let new = format!("{}\n", out.join("\n"));
    toml::from_str::<Config>(&new).context("setting the effort would break the config")?;
    crate::fs_atomic::write(path, new.as_bytes(), None)
        .with_context(|| format!("could not write {}", path.display()))
}

#[derive(Clone, Copy)]
pub(super) enum Section<'a> {
    Model(&'a str),
    Compaction,
    Agent,
}

impl Section<'_> {
    fn header(self) -> String {
        match self {
            Section::Model(alias) => format!("models.{}", toml::Value::String(alias.to_string())),
            Section::Compaction => "compaction".to_string(),
            Section::Agent => "agent".to_string(),
        }
    }

    fn matches_header(self, name: &str) -> bool {
        match self {
            Section::Model(alias) => model_alias(name) == Some(alias),
            Section::Compaction => name.trim() == "compaction",
            Section::Agent => name.trim() == "agent",
        }
    }

    fn dotted_prefix(self) -> Option<&'static str> {
        match self {
            Section::Model(_) => None,
            Section::Compaction => Some("compaction"),
            Section::Agent => Some("agent"),
        }
    }
}

fn set_section_lines(
    path: &Path,
    section: Section<'_>,
    changes: &[(&str, Option<String>)],
) -> Result<()> {
    let text =
        fs::read_to_string(path).with_context(|| format!("could not read {}", path.display()))?;
    toml::from_str::<Config>(&text).context("invalid config")?;
    let spans = table_spans(&text);
    let header = section.header();
    let dotted = section.dotted_prefix();
    let mut out: Vec<String> = Vec::new();
    let mut header_at: Option<usize> = None;
    let mut written: Vec<bool> = vec![false; changes.len()];
    for (n, text_line) in text.lines().enumerate() {
        let table = table_of(&spans, n);
        if spans
            .get(n)
            .is_some_and(|(name, span)| span.start == n && section.matches_header(name))
        {
            header_at = Some(out.len());
        }
        let trimmed = text_line.trim();
        let replaced = changes.iter().enumerate().find(|(i, (key, _))| {
            !written[*i]
                && ((table.is_some_and(|name| section.matches_header(name))
                    && sets_key(trimmed, key))
                    || (table.is_none()
                        && dotted
                            .is_some_and(|prefix| sets_key(trimmed, &format!("{prefix}.{key}")))))
        });
        if let Some((i, (key, line))) = replaced {
            written[i] = true;
            if let Some(line) = line {
                out.push(format!("{key} = {line}"));
            }
            continue;
        }
        out.push(text_line.to_string());
    }
    let added: Vec<String> = changes
        .iter()
        .enumerate()
        .filter_map(|(i, (key, line))| {
            (!written[i])
                .then(|| line.clone().map(|line| format!("{key} = {line}")))
                .flatten()
        })
        .collect();
    if !added.is_empty() {
        let at = match header_at {
            Some(at) => at + 1,
            None => {
                if !out.last().is_some_and(|line| line.trim().is_empty()) {
                    out.push(String::new());
                }
                out.push(format!("[{header}]"));
                out.len()
            }
        };
        for (offset, line) in added.into_iter().enumerate() {
            out.insert(at + offset, line);
        }
    }
    let new = format!("{}\n", out.join("\n"));
    toml::from_str::<Config>(&new).context("the settings change would break the config")?;
    crate::fs_atomic::write(path, new.as_bytes(), None)
        .with_context(|| format!("could not write {}", path.display()))
}

pub fn set_model_number(path: &Path, alias: &str, key: &str, value: Option<u64>) -> Result<()> {
    set_model_setting(path, alias, key, value.map(|n| n.to_string()))
}

pub fn set_model_bool(path: &Path, alias: &str, key: &str, value: bool) -> Result<()> {
    set_model_setting(path, alias, key, Some(value.to_string()))
}

fn set_model_setting(path: &Path, alias: &str, key: &str, value: Option<String>) -> Result<()> {
    set_section_lines(path, Section::Model(alias), &[(key, value)])
}

pub fn set_model_level(path: &Path, alias: &str, level: Option<&str>) -> Result<()> {
    set_model_setting(
        path,
        alias,
        "default_effort",
        level.map(|v| format!("{}", toml::Value::String(v.to_string()))),
    )
}

pub fn set_compaction_number(path: &Path, key: &str, value: Option<u64>) -> Result<()> {
    set_section_lines(
        path,
        Section::Compaction,
        &[(key, value.map(|n| n.to_string()))],
    )
}

pub fn set_agent_number(path: &Path, key: &str, value: Option<u64>) -> Result<()> {
    set_section_lines(path, Section::Agent, &[(key, value.map(|n| n.to_string()))])
}

pub fn has_setting_in(text: &str, section: &str, key: &str) -> bool {
    let spans = table_spans(text);
    let model = section.strip_prefix("models.").map(|rest| {
        rest.strip_prefix('"')
            .and_then(|r| r.strip_suffix('"'))
            .or_else(|| rest.strip_prefix('\'').and_then(|r| r.strip_suffix('\'')))
            .unwrap_or(rest)
    });
    let dotted = (model.is_none()).then(|| format!("{section}.{key}"));
    for (n, line) in text.lines().enumerate() {
        let table = table_of(&spans, n);
        let in_section = match model {
            Some(alias) => table.is_some_and(|name| model_alias(name) == Some(alias)),
            None => table.is_some_and(|name| name.trim() == section),
        };
        let trimmed = line.trim();
        if (in_section && sets_key(trimmed, key))
            || (table.is_none()
                && dotted
                    .as_deref()
                    .is_some_and(|prefix| sets_key(trimmed, prefix)))
        {
            return true;
        }
    }
    false
}

pub fn has_setting(section: &str, key: &str) -> bool {
    fs::read_to_string(crate::config::killi_home().join("config.toml"))
        .is_ok_and(|text| has_setting_in(&text, section, key))
}

fn model_alias(name: &str) -> Option<&str> {
    let key = name.strip_prefix("models.")?;
    Some(
        key.strip_prefix('"')
            .and_then(|k| k.strip_suffix('"'))
            .or_else(|| key.strip_prefix('\'').and_then(|k| k.strip_suffix('\'')))
            .unwrap_or(key),
    )
}

fn is_model_table(name: &str, alias: &str) -> bool {
    model_alias(name) == Some(alias)
}

pub fn remove_models(path: &Path, provider: &str, keep: &[String]) -> Result<Vec<String>> {
    let text =
        fs::read_to_string(path).with_context(|| format!("could not read {}", path.display()))?;
    let config: Config = toml::from_str(&text).context("invalid config")?;
    let stale: Vec<String> = config
        .models
        .iter()
        .filter(|(alias, model)| model.provider == provider && !keep.contains(alias))
        .map(|(alias, _)| alias.clone())
        .collect();
    if stale.is_empty() {
        return Ok(stale);
    }
    let default_stale = config.default_model.as_ref().is_some_and(|alias| {
        let (base, _) = crate::config::split_key_suffix(alias);
        stale.iter().any(|stale| stale == base)
    });
    let backup_stale = config.backup_model.as_ref().is_some_and(|alias| {
        let (base, _) = crate::config::split_key_suffix(alias);
        stale.iter().any(|stale| stale == base)
    });
    let advisor_stale = config.advisor_model.as_ref().is_some_and(|alias| {
        let (base, _) = crate::config::split_key_suffix(alias);
        stale.iter().any(|stale| stale == base)
    });
    let replacement = keep
        .iter()
        .find(|alias| {
            config.models.contains_key(*alias)
                && config.model_supports(alias, crate::config::Surface::Root)
        })
        .cloned();
    if default_stale && replacement.is_none() {
        bail!(
            "removing these models would leave default_model pointing at a model that is gone; keep one or change default_model"
        );
    }
    let spans = table_spans(&text);
    let lines: Vec<&str> = text.lines().collect();
    let mut drop = vec![false; lines.len()];
    for (name, span) in &spans {
        let Some(alias) = model_alias(name) else {
            continue;
        };
        if stale.iter().any(|stale| stale == alias) {
            let blank = |n: usize| lines[n].trim().is_empty();
            let mut end = span.end;
            while end > span.start + 1
                && (blank(end - 1) || lines[end - 1].trim_start().starts_with('#'))
            {
                end -= 1;
            }
            while end < span.end && blank(end) {
                end += 1;
            }

            let mut start = span.start;
            while start > 0 && lines[start - 1].trim_start().starts_with('#') {
                start -= 1;
            }
            if start == 0 {
                start = span.start;
            }
            drop[start..end].fill(true);
        }
    }
    let out: Vec<&str> = text
        .lines()
        .enumerate()
        .filter(|(n, _)| !drop[*n])
        .map(|(_, line)| line)
        .collect();
    let new = format!("{}\n", out.join("\n"));
    toml::from_str::<Config>(&new).context("removing models would break the config")?;
    crate::fs_atomic::write(path, new.as_bytes(), None)
        .with_context(|| format!("could not write {}", path.display()))?;
    if default_stale && let Some(replacement) = &replacement {
        set_default_model(path, replacement)?;
    }
    if backup_stale {
        set_backup_model(path, replacement.as_deref())?;
    }

    if advisor_stale {
        set_advisor_model(path, None)?;
    }
    Ok(stale)
}

#[cfg(test)]
mod tests {
    use crate::test_temp::{Home, TempDir};

    use super::*;

    fn config(text: &str) -> (TempDir, Home) {
        let dir = TempDir::new("killi-settings-writer");
        let home = Home::set(dir.path());
        fs::create_dir_all(crate::config::killi_home()).unwrap();
        fs::write(crate::config::killi_home().join("config.toml"), text).unwrap();
        (dir, home)
    }

    #[test]
    fn a_model_number_keeps_comments_and_other_tables() {
        let (_dir, _home) = config(
            "# top note\n[models.\"acme/fast\"] # keep\nprovider = \"acme\"\nmodel = \"fast\"\n# about size\nmax_context_size = 100000\n\n[agent]\nswarm = true # keep too\n",
        );
        let path = crate::config::killi_home().join("config.toml");
        set_model_number(&path, "acme/fast", "max_context_size", Some(120_000)).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("# top note"), "{text}");
        assert!(text.contains("[models.\"acme/fast\"] # keep"), "{text}");
        assert!(
            text.contains("# about size\nmax_context_size = 120000"),
            "{text}"
        );
        assert!(text.contains("swarm = true # keep too"), "{text}");
    }

    #[test]
    fn a_new_table_and_a_removed_line_round_trip() {
        let (_dir, _home) =
            config("[models.\"acme/fast\"]\nprovider = \"acme\"\nmodel = \"fast\"\n");
        let path = crate::config::killi_home().join("config.toml");
        set_compaction_number(&path, "summary_tokens", Some(32_000)).unwrap();
        set_agent_number(&path, "swarm_parallel", Some(12)).unwrap();
        set_model_bool(&path, "acme/fast", "public_only", true).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("[compaction]\nsummary_tokens = 32000"),
            "{text}"
        );
        assert!(text.contains("[agent]\nswarm_parallel = 12"), "{text}");
        assert!(text.contains("public_only = true"), "{text}");
        set_compaction_number(&path, "summary_tokens", None).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains("summary_tokens"), "{text}");
        assert!(text.contains("swarm_parallel = 12"), "{text}");
    }

    #[test]
    fn has_setting_in_accepts_dotted_and_section_forms() {
        let text = "agent.swarm_parallel = 8\n[compaction]\nsummary_tokens = 10000\n[models.\"acme/fast\"]\npublic_only = true\n";
        assert!(has_setting_in(text, "agent", "swarm_parallel"));
        assert!(has_setting_in(text, "compaction", "summary_tokens"));
        assert!(has_setting_in(text, "models.\"acme/fast\"", "public_only"));
        assert!(!has_setting_in(text, "compaction", "user_tokens"));
        assert!(!has_setting_in(text, "agent", "swarm_parallel_extra"));
    }
}
