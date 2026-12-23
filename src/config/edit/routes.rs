use std::fs;
use std::path::Path;

use anyhow::{Context, Result, bail};

use super::text::{line_key, sets_key, table_of, table_spans};
use crate::config::{Config, RouteEntry};

pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 40
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

pub fn set_route(path: &Path, name: &str, entry: &RouteEntry) -> Result<()> {
    let table = route_table(name)?;
    let models = (!entry.models.is_empty()).then(|| {
        let values = entry
            .models
            .iter()
            .map(|alias| toml::Value::String(alias.clone()))
            .collect();
        format!("models = {}", toml::Value::Array(values))
    });
    let keys = [
        (
            "purpose",
            (!entry.purpose.is_empty()).then(|| toml_line("purpose", &entry.purpose)),
        ),
        ("models", models),
        (
            "spare",
            (!entry.spare.is_empty()).then(|| {
                if entry.spare.len() == 1 {
                    toml_line("spare", &entry.spare[0])
                } else {
                    let values = entry
                        .spare
                        .iter()
                        .map(|alias| toml::Value::String(alias.clone()))
                        .collect();
                    format!("spare = {}", toml::Value::Array(values))
                }
            }),
        ),
        (
            "effort",
            entry.effort.as_deref().map(|s| toml_line("effort", s)),
        ),
        ("off", entry.off.then(|| "off = true".to_string())),
    ];
    set_table_keys(path, &table, &keys, true)
}

pub fn remove_route(path: &Path, name: &str) -> Result<()> {
    let table = route_table(name)?;
    set_table_keys(
        path,
        &table,
        &[
            ("purpose", None),
            ("models", None),
            ("spare", None),
            ("effort", None),
            ("off", None),
        ],
        true,
    )
}

pub fn set_model_public_only(path: &Path, alias: &str, public_only: bool) -> Result<()> {
    let text =
        fs::read_to_string(path).with_context(|| format!("could not read {}", path.display()))?;
    let config: Config = toml::from_str(&text).context("the config file does not parse")?;
    if !config.models.contains_key(alias) {
        bail!("`{alias}` is not a configured model");
    }
    let table = model_table(alias);
    let line = public_only.then(|| "public_only = true".to_string());
    set_table_keys(path, &table, &[("public_only", line)], false)
}

fn route_table(name: &str) -> Result<String> {
    if !valid_name(name) {
        bail!("`{name}` is not a valid route name (lower case letters, digits and dashes)");
    }
    Ok(format!("routes.{name}"))
}

fn model_table(alias: &str) -> String {
    format!("models.{}", toml::Value::String(alias.to_string()))
}

fn toml_line(key: &str, value: &str) -> String {
    format!("{key} = {}", toml::Value::String(value.to_string()))
}

fn set_table_keys(
    path: &Path,
    table: &str,
    keys: &[(&str, Option<String>)],
    drop_empty: bool,
) -> Result<()> {
    let text =
        fs::read_to_string(path).with_context(|| format!("could not read {}", path.display()))?;
    let spans = table_spans(&text);
    let first = spans
        .iter()
        .find(|(name, _)| header_matches(name, table))
        .map(|(_, span)| span.start);
    let names: Vec<&str> = keys.iter().map(|(key, _)| *key).collect();
    let empty = drop_empty
        && keys.iter().all(|(_, value)| value.is_none())
        && first.is_some_and(|start| {
            spans
                .iter()
                .find(|(_, span)| span.start == start)
                .is_some_and(|(_, span)| {
                    !(span.start + 1..span.end).any(|n| {
                        let source = text.lines().nth(n).unwrap_or_default();
                        let dotted = table_of(&spans, n).is_none();
                        line_key(source).is_some()
                            && !names.iter().any(|key| {
                                sets_key(source.trim(), key)
                                    || (dotted
                                        && sets_key(source.trim(), &format!("{table}.{key}")))
                            })
                    })
                })
        });
    let mut pending: Vec<(String, String)> = keys
        .iter()
        .filter_map(|(key, value)| value.as_ref().map(|v| (key.to_string(), v.clone())))
        .collect();
    let mut out: Vec<String> = Vec::new();
    let mut header = None;
    let mut dotted_at = None;
    for (n, source) in text.lines().enumerate() {
        if Some(n) == first {
            header = Some(out.len());
            if empty {
                continue;
            }
        }
        let trimmed = source.trim();
        let owner = table_of(&spans, n);
        let dotted = owner.is_none();
        let hit = names.iter().find(|&&key| {
            (owner.is_some_and(|name| header_matches(name, table)) && sets_key(trimmed, key))
                || (dotted && sets_key(trimmed, &format!("{table}.{key}")))
        });
        if let Some(&key) = hit {
            if let Some(pos) = pending.iter().position(|(name, _)| name == key) {
                let (_, value) = pending.remove(pos);
                let mut value = if dotted {
                    format!("{table}.{value}")
                } else {
                    value
                };
                if let Some((_, comment)) = source.split_once('#') {
                    value.push_str(&format!(" #{comment}"));
                }
                let at = out.len();
                out.push(value);
                if dotted && dotted_at.is_none() {
                    dotted_at = Some(at);
                }
            }
            continue;
        }
        out.push(source.to_string());
    }
    if !pending.is_empty() {
        let at = match dotted_at {
            Some(at) => at,
            None => match header {
                Some(at) if !empty => at + 1,
                None => {
                    out.push(String::new());
                    out.push(format!("[{table}]"));
                    out.len()
                }
                Some(at) => {
                    out.insert(at, format!("[{table}]"));
                    at + 1
                }
            },
        };
        for (offset, (_, value)) in pending.drain(..).enumerate() {
            out.insert(at + offset, value);
        }
    }
    let new = format!("{}\n", out.join("\n"));
    toml::from_str::<Config>(&new)
        .with_context(|| format!("setting `{table}` would break the config"))?;
    crate::fs_atomic::write(path, new.as_bytes(), None)
        .with_context(|| format!("could not write {}", path.display()))
}

fn header_matches(name: &str, table: &str) -> bool {
    if name == table {
        return true;
    }
    match (name.strip_prefix("routes."), table.strip_prefix("routes.")) {
        (Some(a), Some(b)) => unquote(a) == b,
        _ => match (name.strip_prefix("models."), table.strip_prefix("models.")) {
            (Some(a), Some(b)) => unquote(a) == unquote(b),
            _ => false,
        },
    }
}

fn unquote(name: &str) -> &str {
    name.strip_prefix('"')
        .and_then(|name| name.strip_suffix('"'))
        .or_else(|| {
            name.strip_prefix('\'')
                .and_then(|name| name.strip_suffix('\''))
        })
        .unwrap_or(name)
}

#[cfg(test)]
mod tests {
    use crate::config::RouteEntry;
    use crate::test_temp::TempDir;

    #[test]
    fn a_new_route_is_added_without_touching_comments_or_other_tables() {
        let root = TempDir::new("killi-route-add");
        let path = root.join("config.toml");
        std::fs::write(
            &path,
            "# my config\n[providers.demo]\ntype = \"openai\" # a note\n",
        )
        .unwrap();
        let entry = RouteEntry {
            purpose: "find code and facts".into(),
            models: vec!["demo/a".into(), "demo/b".into()],
            spare: vec!["demo/c".into()],
            effort: Some("high".into()),
            off: false,
        };
        super::set_route(&path, "web-search", &entry).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# my config"), "{text}");
        assert!(text.contains("type = \"openai\" # a note"), "{text}");
        assert!(text.contains("[routes.web-search]"), "{text}");
        assert!(text.contains("purpose = \"find code and facts\""), "{text}");
        assert!(text.contains("models = [\"demo/a\", \"demo/b\"]"), "{text}");
        let config: crate::config::Config = toml::from_str(&text).unwrap();
        assert_eq!(config.routes["web-search"].models, entry.models);
        assert_eq!(config.routes["web-search"].spare, ["demo/c"]);
        assert_eq!(config.routes["web-search"].effort.as_deref(), Some("high"));
    }

    #[test]
    fn editing_and_removing_a_route_keeps_comments_and_other_routes() {
        let root = TempDir::new("killi-route-edit");
        let path = root.join("config.toml");
        std::fs::write(
            &path,
            "# my config\n[routes.code] # keep me\npurpose = \"write code\" # note\nmodels = [\"p/a\"]\n\n[routes.web]\npurpose = \"research\"\nmodels = [\"p/b\"]\n",
        )
        .unwrap();
        let entry = RouteEntry {
            purpose: "bug fixes".into(),
            models: vec!["p/c".into()],
            spare: Vec::new(),
            effort: None,
            off: true,
        };
        super::set_route(&path, "code", &entry).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# my config"), "{text}");
        assert!(text.contains("[routes.code] # keep me"), "{text}");
        assert!(text.contains("purpose = \"bug fixes\" # note"), "{text}");
        assert!(text.contains("off = true"), "{text}");
        assert!(!text.contains("p/a"), "{text}");
        assert!(
            text.contains("[routes.web]\npurpose = \"research\""),
            "{text}"
        );
        super::remove_route(&path, "code").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("[routes.code]"), "{text}");
        assert!(text.contains("# my config"), "{text}");
        assert!(text.contains("[routes.web]"), "{text}");
        let config: crate::config::Config = toml::from_str(&text).unwrap();
        assert!(!config.routes.contains_key("code"));
        assert!(config.routes.contains_key("web"));
        assert!(super::set_route(&path, "Bad Name", &entry).is_err());
    }

    #[test]
    fn public_only_is_written_in_the_models_table() {
        let root = TempDir::new("killi-public-only");
        let path = root.join("config.toml");
        std::fs::write(
            &path,
            "# keep\n[models.\"p/one\"]\nprovider = \"p\" # note\nmodel = \"one\"\n",
        )
        .unwrap();
        super::set_model_public_only(&path, "p/one", true).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# keep"), "{text}");
        assert!(text.contains("provider = \"p\" # note"), "{text}");
        assert!(text.contains("public_only = true"), "{text}");
        let config: crate::config::Config = toml::from_str(&text).unwrap();
        assert!(config.models["p/one"].public_only);
        super::set_model_public_only(&path, "p/one", false).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("public_only"), "{text}");
        assert!(text.contains("model = \"one\""), "{text}");
        assert!(super::set_model_public_only(&path, "p/missing", true).is_err());
    }

    #[test]
    fn one_spare_is_written_as_a_string_and_several_as_a_list() {
        let root = TempDir::new("killi-route-spares-write");
        let path = root.join("config.toml");
        std::fs::write(&path, "[providers.demo]\ntype = \"openai\"\n").unwrap();
        let mut entry = RouteEntry {
            purpose: "writes".into(),
            models: vec!["demo/a".into()],
            spare: vec!["demo/c".into()],
            effort: None,
            off: false,
        };
        super::set_route(&path, "code", &entry).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("spare = \"demo/c\""), "{text}");
        entry.spare = vec!["demo/c".into(), "demo/d".into()];
        super::set_route(&path, "code", &entry).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("spare = [\"demo/c\", \"demo/d\"]"), "{text}");
        let config: crate::config::Config = toml::from_str(&text).unwrap();
        assert_eq!(config.routes["code"].spare, entry.spare);
        entry.spare.clear();
        super::set_route(&path, "code", &entry).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("spare"), "{text}");
    }
}
