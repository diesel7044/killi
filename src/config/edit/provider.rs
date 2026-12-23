use std::fs;
use std::path::Path;

use anyhow::{Context, Result, bail};

use super::text::{array_header_name, is_header, line_key, table_of, table_spans};
use crate::config::Config;

pub(crate) const KEY_FIELDS: [&str; 2] = ["api_key", "api_key_env"];

pub(crate) fn with_provider_fields(
    text: &str,
    provider: &str,
    fields: &toml::Table,
) -> Result<(String, Vec<String>)> {
    let parsed: toml::Table = toml::from_str(text).context("invalid config")?;
    let current = parsed
        .get("providers")
        .and_then(|providers| providers.get(provider))
        .and_then(toml::Value::as_table);
    let has = |field: &str| current.is_some_and(|table| table.contains_key(field));
    let mut changed: Vec<(String, toml::Value)> = Vec::new();
    for (field, value) in fields {
        let old = current.and_then(|table| table.get(field));
        let value = match (value, old) {
            (toml::Value::Table(given), Some(toml::Value::Table(had))) => {
                let mut merged = had.clone();
                merged.extend(given.clone());
                toml::Value::Table(merged)
            }
            _ => value.clone(),
        };
        let key_twin = KEY_FIELDS.contains(&field.as_str())
            && KEY_FIELDS
                .iter()
                .any(|other| *other != field.as_str() && has(other));
        if old != Some(&value) || key_twin {
            changed.push((field.clone(), value));
        }
    }
    if changed.is_empty() {
        return Ok((text.to_string(), Vec::new()));
    }

    let replaced_by = |key: &str| {
        changed.iter().position(|(name, _)| {
            name == key || (KEY_FIELDS.contains(&name.as_str()) && KEY_FIELDS.contains(&key))
        })
    };
    let table = format!("providers.{provider}");
    let spans = table_spans(text);
    let Some(header) = spans
        .iter()
        .find(|(name, _)| *name == table)
        .map(|(_, span)| span.start)
    else {
        bail!("no [{table}] table to write to")
    };
    let mut out: Vec<String> = Vec::new();
    let mut written = vec![false; changed.len()];
    let mut under_header = 0;
    for (n, line) in text.lines().enumerate() {
        let in_table = table_of(&spans, n);
        if in_table == Some(table.as_str()) {
            if let Some(at) = line_key(line).and_then(replaced_by) {
                if !written[at] {
                    let (field, value) = &changed[at];
                    out.push(format!("{field} = {value}"));
                    written[at] = true;
                }
                continue;
            }
        } else if let Some(field) = in_table
            .and_then(|name| name.strip_prefix(&table))
            .and_then(|rest| rest.strip_prefix('.'))
            .and_then(|rest| rest.split('.').next())
        {
            let trimmed = line.trim();
            if replaced_by(field).is_some() && !trimmed.is_empty() && !trimmed.starts_with('#') {
                continue;
            }
        }
        out.push(line.to_string());
        if n == header {
            under_header = out.len();
        }
    }
    let unwritten = changed
        .iter()
        .zip(&written)
        .filter(|(_, written)| !**written)
        .map(|((field, value), _)| format!("{field} = {value}"));
    out.splice(under_header..under_header, unwritten);
    let new = format!("{}\n", out.join("\n"));
    toml::from_str::<Config>(&new).context("writing the provider would break the config")?;
    Ok((new, changed.into_iter().map(|(field, _)| field).collect()))
}

pub fn add_provider_key(path: &Path, provider: &str, key: &str) -> Result<bool> {
    let text =
        fs::read_to_string(path).with_context(|| format!("could not read {}", path.display()))?;
    let table = format!("providers.{provider}");
    let spans = table_spans(&text);
    let header = spans
        .iter()
        .find(|(name, _)| *name == table)
        .map(|(_, span)| span.start)
        .with_context(|| format!("no [{table}] table to add a key to"))?;
    let existing = text
        .lines()
        .enumerate()
        .find(|(n, line)| {
            table_of(&spans, *n) == Some(table.as_str()) && line_key(line) == Some("api_keys")
        })
        .map(|(n, _)| n);
    let mut out: Vec<String> = Vec::new();
    for (n, line) in text.lines().enumerate() {
        if Some(n) == existing {
            let mut keys =
                key_array(line).with_context(|| format!("invalid api_keys in [{table}]"))?;
            if keys.iter().any(|known| known == key) {
                return Ok(false);
            }
            keys.push(key.to_string());
            out.push(array_line(&keys));
        } else {
            out.push(line.to_string());
        }
        if n == header && existing.is_none() {
            out.push(array_line(&[key.to_string()]));
        }
    }
    let new = format!("{}\n", out.join("\n"));
    toml::from_str::<Config>(&new).context("adding the key would break the config")?;
    crate::fs_atomic::write(path, new.as_bytes(), Some(0o600))
        .with_context(|| format!("could not write {}", path.display()))?;
    Ok(true)
}

pub fn remove_provider_key_at(path: &Path, provider: &str, index: usize) -> Result<()> {
    let text =
        fs::read_to_string(path).with_context(|| format!("could not read {}", path.display()))?;
    let table = format!("providers.{provider}");
    let spans = table_spans(&text);
    let mut out: Vec<String> = Vec::new();
    let mut removed = false;
    for (n, line) in text.lines().enumerate() {
        if table_of(&spans, n) == Some(table.as_str()) && line_key(line) == Some("api_keys") {
            let mut keys =
                key_array(line).with_context(|| format!("invalid api_keys in [{table}]"))?;
            if index >= keys.len() {
                anyhow::bail!("there is no api_keys entry {}", index + 1);
            }
            keys.remove(index);
            out.push(array_line(&keys));
            removed = true;
        } else {
            out.push(line.to_string());
        }
    }
    if !removed {
        anyhow::bail!("no api_keys entry in [{table}]");
    }
    let new = format!("{}\n", out.join("\n"));
    toml::from_str::<Config>(&new).context("removing the key would break the config")?;
    crate::fs_atomic::write(path, new.as_bytes(), Some(0o600))
        .with_context(|| format!("could not write {}", path.display()))?;
    Ok(())
}

fn key_array(line: &str) -> Option<Vec<String>> {
    let value = line.split_once('=')?.1.trim();
    let parsed: toml::Value = toml::from_str(&format!("v = {value}")).ok()?;
    parsed
        .get("v")?
        .as_array()?
        .iter()
        .map(|value| value.as_str().map(str::to_string))
        .collect()
}

fn array_line(keys: &[String]) -> String {
    let values = keys.iter().cloned().map(toml::Value::String);
    format!("api_keys = {}", toml::Value::Array(values.collect()))
}

pub fn remove_provider_key(path: &Path, provider: &str) -> Result<bool> {
    let text =
        fs::read_to_string(path).with_context(|| format!("could not read {}", path.display()))?;
    let table = format!("providers.{provider}");
    let spans = table_spans(&text);
    let mut out: Vec<&str> = Vec::new();
    let mut removed = false;
    for (n, line) in text.lines().enumerate() {
        if table_of(&spans, n) == Some(table.as_str()) && line.trim().starts_with("api_key") {
            removed = true;
            continue;
        }
        out.push(line);
    }
    if removed {
        let new = format!("{}\n", out.join("\n"));
        toml::from_str::<Config>(&new).context("removing the key would break the config")?;
        crate::fs_atomic::write(path, new.as_bytes(), None)
            .with_context(|| format!("could not write {}", path.display()))?;
    }
    Ok(removed)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct EditableKey {
    pub name: Option<String>,
    pub key: Option<String>,
    pub key_env: Option<String>,
    pub off: bool,
}

pub(crate) enum KeyEdit {
    Add(EditableKey),
    SetOff(usize, bool),
    Move(usize, usize),
    Rename(usize, Option<String>),
    Remove(usize),
}

pub(crate) fn editable_keys(config: &Config, provider: &str) -> Vec<EditableKey> {
    let Some(provider) = config.providers.get(provider) else {
        return Vec::new();
    };
    let mut keys = Vec::new();
    if let Some(var) = &provider.api_key_env {
        keys.push(EditableKey {
            key_env: Some(var.clone()),
            ..EditableKey::default()
        });
    } else if let Some(key) = &provider.api_key {
        keys.push(EditableKey {
            key: Some(key.clone()),
            ..EditableKey::default()
        });
    }
    for var in &provider.api_key_envs {
        keys.push(EditableKey {
            key_env: Some(var.clone()),
            ..EditableKey::default()
        });
    }
    for key in &provider.api_keys {
        keys.push(EditableKey {
            key: Some(key.clone()),
            ..EditableKey::default()
        });
    }
    for named in &provider.keys {
        keys.push(EditableKey {
            name: named.name.clone(),
            key: named.key.clone(),
            key_env: named.key_env.clone(),
            off: named.off,
        });
    }
    keys
}

pub(crate) fn apply_key_edit(path: &Path, provider: &str, edit: KeyEdit) -> Result<()> {
    let text =
        fs::read_to_string(path).with_context(|| format!("could not read {}", path.display()))?;
    let config: Config = toml::from_str(&text).context("invalid config")?;
    if !config.providers.contains_key(provider) {
        bail!("no [providers.{provider}] table to write to");
    }
    let mut keys = editable_keys(&config, provider);
    match edit {
        KeyEdit::Add(key) => keys.push(key),
        KeyEdit::SetOff(index, off) => {
            let key = keys
                .get_mut(index)
                .with_context(|| format!("there is no key {}", index + 1))?;
            key.off = off;
        }
        KeyEdit::Move(index, to) => {
            if index >= keys.len() || to >= keys.len() {
                bail!("there is no key at that position");
            }
            let key = keys.remove(index);
            let at = if to > index { to - 1 } else { to };
            keys.insert(at, key);
        }
        KeyEdit::Rename(index, name) => {
            let key = keys
                .get_mut(index)
                .with_context(|| format!("there is no key {}", index + 1))?;
            key.name = name;
        }
        KeyEdit::Remove(index) => {
            if index >= keys.len() {
                bail!("there is no key {}", index + 1);
            }
            keys.remove(index);
        }
    }
    let new = write_named_keys(&text, provider, &keys)?;
    toml::from_str::<Config>(&new).context("editing the keys would break the config")?;
    crate::fs_atomic::write(path, new.as_bytes(), Some(0o600))
        .with_context(|| format!("could not write {}", path.display()))?;
    Ok(())
}

fn write_named_keys(text: &str, provider: &str, keys: &[EditableKey]) -> Result<String> {
    let table = format!("providers.{provider}");
    let key_table = format!("{table}.keys");
    let spans = table_spans(text);
    let header = spans
        .iter()
        .find(|(name, _)| *name == table)
        .map(|(_, span)| span.start)
        .with_context(|| format!("no [{table}] table to write to"))?;
    let next_header = spans
        .iter()
        .map(|(_, span)| span.start)
        .find(|start| *start > header)
        .unwrap_or(text.lines().count());
    let mut out: Vec<String> = Vec::new();
    let mut skipping_block = false;
    let mut array_depth: Option<i32> = None;
    for (n, line) in text.lines().enumerate() {
        if n == next_header {
            for key in keys {
                out.extend(key_lines(provider, key));
                out.push(String::new());
            }
        }
        if skipping_block {
            if is_header(line) {
                skipping_block = false;
            } else {
                continue;
            }
        }
        if array_header_name(line).as_deref() == Some(key_table.as_str()) {
            skipping_block = true;
            continue;
        }
        if let Some(depth) = array_depth {
            let depth = depth + line.chars().filter(|&c| c == '[').count() as i32
                - line.chars().filter(|&c| c == ']').count() as i32;
            array_depth = (depth > 0).then_some(depth);
            continue;
        }
        if table_of(&spans, n) == Some(table.as_str()) {
            let field = line_key(line);
            if matches!(
                field,
                Some("api_key" | "api_key_env" | "api_keys" | "api_key_envs")
            ) {
                let depth = line.chars().filter(|&c| c == '[').count() as i32
                    - line.chars().filter(|&c| c == ']').count() as i32;
                array_depth = (depth > 0).then_some(depth);
                continue;
            }
        }
        out.push(line.to_string());
    }
    if next_header >= text.lines().count() {
        for key in keys {
            out.extend(key_lines(provider, key));
            out.push(String::new());
        }
    }
    let new = format!("{}\n", out.join("\n").trim_end());
    Ok(new)
}

fn key_lines(provider: &str, key: &EditableKey) -> Vec<String> {
    let mut lines = vec![format!("[[providers.{provider}.keys]]")];
    let quote = |value: &str| toml::Value::String(value.to_string()).to_string();
    if let Some(name) = &key.name {
        lines.push(format!("name = {}", quote(name)));
    }
    if let Some(value) = &key.key {
        lines.push(format!("key = {}", quote(value)));
    }
    if let Some(env) = &key.key_env {
        lines.push(format!("key_env = {}", quote(env)));
    }
    if key.off {
        lines.push("off = true".to_string());
    }
    lines
}
