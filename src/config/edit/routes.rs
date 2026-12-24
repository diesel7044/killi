use std::fs;
use std::path::Path;

use anyhow::{Context, Result, bail};

use super::text::{
    key_path_parts, line_key, path_belongs_to_route, path_is_delegation_agent, sets_key,
    split_path, statement_end, table_of, table_spans,
};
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
    if !valid_name(name) {
        bail!("`{name}` is not a valid route name (lower case letters, digits and dashes)");
    }
    let text =
        fs::read_to_string(path).with_context(|| format!("could not read {}", path.display()))?;
    let config: Config = toml::from_str(&text).context("the config file does not parse")?;
    if !config.routes.contains_key(name) {
        bail!("route `{name}` is not in the config");
    }
    let new = remove_route_from_text(&text, name);
    let new_config: Config = toml::from_str(&new)
        .with_context(|| format!("removing route `{name}` would break the config"))?;
    if new_config.routes.contains_key(name) {
        bail!("removing route `{name}` left the route behind");
    }
    if new_config.delegation.agents.contains_key(name) {
        bail!("removing route `{name}` left a delegation agent behind");
    }
    crate::fs_atomic::write(path, new.as_bytes(), None)
        .with_context(|| format!("could not write {}", path.display()))
}

fn remove_route_from_text(text: &str, name: &str) -> String {
    let spans = table_spans(text);
    let lines: Vec<&str> = text.lines().collect();
    let mut out: Vec<String> = Vec::new();
    let mut n = 0;
    while n < lines.len() {
        let source = lines[n];
        let owner = table_of(&spans, n);
        let owner_parts = owner.map(split_path);
        let owner_is_route = owner_parts
            .as_deref()
            .is_some_and(|p| path_belongs_to_route(p, name));
        let owner_is_delegation = owner_parts
            .as_deref()
            .is_some_and(|p| path_is_delegation_agent(p, name));
        if owner_is_route || owner_is_delegation {
            let is_header_line = spans.iter().any(|(_, span)| span.start == n);
            if is_header_line {
                n += 1;
                continue;
            }
            let trimmed = source.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                out.push(source.to_string());
                n += 1;
                continue;
            }
            if line_key(source).is_some() {
                n = statement_end(&lines, n);
                continue;
            }
            out.push(source.to_string());
            n += 1;
            continue;
        }
        if line_key(source).is_some() {
            let parts = key_path_parts(owner, source);
            if let Some(parts) = parts.as_deref()
                && (path_belongs_to_route(parts, name) || path_is_delegation_agent(parts, name))
            {
                n = statement_end(&lines, n);
                continue;
            }
        }
        out.push(source.to_string());
        n += 1;
    }
    let mut new = out.join("\n");
    if !new.ends_with('\n') {
        new.push('\n');
    }
    new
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
    let new = set_table_keys_in_text(&text, table, keys, drop_empty)?;
    crate::fs_atomic::write(path, new.as_bytes(), None)
        .with_context(|| format!("could not write {}", path.display()))
}

fn set_table_keys_in_text(
    text: &str,
    table: &str,
    keys: &[(&str, Option<String>)],
    drop_empty: bool,
) -> Result<String> {
    let spans = table_spans(text);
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
                    let lines: Vec<&str> = text.lines().collect();
                    let mut n = span.start + 1;
                    while n < span.end {
                        let source = lines.get(n).copied().unwrap_or_default();
                        let owner = table_of(&spans, n);
                        let dotted = owner.is_none();
                        let hit = names.iter().any(|&key| {
                            (owner.is_some_and(|name| header_matches(name, table))
                                && sets_key(source.trim(), key))
                                || (dotted && sets_key(source.trim(), &format!("{table}.{key}")))
                        });
                        if line_key(source).is_some() {
                            let end = super::text::statement_end(&lines, n);
                            if !hit {
                                return false;
                            }
                            n = end;
                            continue;
                        }
                        n += 1;
                    }
                    true
                })
        });
    let mut pending: Vec<(String, String)> = keys
        .iter()
        .filter_map(|(key, value)| value.as_ref().map(|v| (key.to_string(), v.clone())))
        .collect();
    let lines: Vec<&str> = text.lines().collect();
    let mut out: Vec<String> = Vec::new();
    let mut header = None;
    let mut dotted_at = None;
    let mut n = 0;
    while n < lines.len() {
        let source = lines[n];
        if Some(n) == first {
            header = Some(out.len());
            if empty {
                n += 1;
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
            let end = super::text::statement_end(&lines, n);
            if let Some(pos) = pending.iter().position(|(name, _)| name == key) {
                let (_, value) = pending.remove(pos);
                let mut value = if dotted {
                    format!("{table}.{value}")
                } else {
                    value
                };
                if let Some(at) = super::text::comment_start(source) {
                    let comment = &source[at + 1..];
                    value.push_str(&format!(" #{comment}"));
                }
                let at = out.len();
                out.push(value);
                if dotted && dotted_at.is_none() {
                    dotted_at = Some(at);
                }
            }
            n = end;
            continue;
        }
        out.push(source.to_string());
        n += 1;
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
    Ok(new)
}

fn header_matches(name: &str, table: &str) -> bool {
    if name == table {
        return true;
    }
    split_path(name) == split_path(table)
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

    #[test]
    fn multiline_value_is_replaced_as_one_statement() {
        let root = TempDir::new("killi-route-multiline");
        let path = root.join("config.toml");
        std::fs::write(
            &path,
            "[routes.code]\npurpose = \"old\"\nmodels = [\n  \"p/a\",\n  \"p/b\",\n]\nspare = \"p/c\"\n",
        )
        .unwrap();
        let entry = RouteEntry {
            purpose: "new".into(),
            models: vec!["p/x".into()],
            spare: vec!["p/c".into()],
            effort: None,
            off: false,
        };
        super::set_route(&path, "code", &entry).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("p/a"), "{text}");
        assert!(!text.contains("p/b"), "{text}");
        assert!(text.contains("models = [\"p/x\"]"), "{text}");
        assert!(text.contains("spare = \"p/c\""), "{text}");
        let config: crate::config::Config = toml::from_str(&text).unwrap();
        assert_eq!(config.routes["code"].models, ["p/x"]);
    }

    #[test]
    fn multiline_value_is_removed_as_one_statement() {
        let root = TempDir::new("killi-route-multiline-rm");
        let path = root.join("config.toml");
        std::fs::write(
            &path,
            "[routes.code]\npurpose = \"old\"\nmodels = [\n  \"p/a\",\n  \"p/b\",\n]\n\n[routes.keep]\npurpose = \"k\"\nmodels = [\"p/k\"]\n",
        )
        .unwrap();
        super::remove_route(&path, "code").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("p/a"), "{text}");
        assert!(!text.contains("p/b"), "{text}");
        assert!(!text.contains("[routes.code]"), "{text}");
        assert!(text.contains("[routes.keep]"), "{text}");
        let config: crate::config::Config = toml::from_str(&text).unwrap();
        assert!(!config.routes.contains_key("code"));
        assert!(config.routes.contains_key("keep"));
    }

    #[test]
    fn remove_route_removes_all_forms_and_unknown_keys() {
        let root = TempDir::new("killi-route-all-forms");
        let path = root.join("config.toml");
        std::fs::write(
            &path,
            "routes.top.models = [\"p/t\"]\nroutes.top.purpose = \"t\"\ndelegation.agents.top.models = [\"p/d\"]\n\n[providers.p]\ntype = \"openai\"\n\n[routes.keep]\npurpose = \"keep\"\nmodels = [\"p/k\"]\n\n[other]\nx = 1\n",
        )
        .unwrap();
        super::remove_route(&path, "top").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("routes.top"), "{text}");
        assert!(!text.contains("delegation.agents.top"), "{text}");
        assert!(text.contains("[routes.keep]"), "{text}");
        assert!(text.contains("[other]\nx = 1"), "{text}");
        let config: crate::config::Config = toml::from_str(&text).unwrap();
        assert!(!config.routes.contains_key("top"));
        assert!(!config.delegation.agents.contains_key("top"));
        assert!(config.routes.contains_key("keep"));

        let path2 = root.join("config2.toml");
        std::fs::write(
            &path2,
            "[providers.p]\ntype = \"openai\"\n\n[routes]\nkeep_inline.models = [\"p/k\"]\nold.models = [\"p/o\"]\nold.purpose = \"old\"\ninline = { models = [\"p/i\"], purpose = \"inline\" }\n\n[routes.\"quoted\"]\npurpose = \"q\"\nmodels = [\"p/a\"]\ncustom = \"extra\"\n\n[ routes . spaced ]\npurpose = \"s\"\nmodels = [\"p/s\"]\nunknown_key = 1\n\n[routes.keep]\npurpose = \"keep\"\nmodels = [\"p/k\"]\n\n[other]\nx = 1\n",
        )
        .unwrap();
        super::remove_route(&path2, "old").unwrap();
        let text = std::fs::read_to_string(&path2).unwrap();
        assert!(!text.contains("old"), "{text}");
        super::remove_route(&path2, "quoted").unwrap();
        let text = std::fs::read_to_string(&path2).unwrap();
        assert!(!text.contains("quoted"), "{text}");
        assert!(!text.contains("custom"), "{text}");
        super::remove_route(&path2, "spaced").unwrap();
        let text = std::fs::read_to_string(&path2).unwrap();
        assert!(!text.contains("spaced"), "{text}");
        assert!(!text.contains("unknown_key"), "{text}");
        super::remove_route(&path2, "inline").unwrap();
        let text = std::fs::read_to_string(&path2).unwrap();
        assert!(!text.contains("inline ="), "{text}");
        assert!(!text.contains("\"inline\""), "{text}");
        assert!(text.contains("keep_inline.models"), "{text}");
        assert!(text.contains("[routes.keep]"), "{text}");
        assert!(text.contains("[other]\nx = 1"), "{text}");
        let config: crate::config::Config = toml::from_str(&text).unwrap();
        for name in ["old", "quoted", "spaced", "inline"] {
            assert!(
                !config.routes.contains_key(name),
                "{name} still there: {text}"
            );
        }
        assert!(config.routes.contains_key("keep"));
        assert!(config.routes.contains_key("keep_inline"));
    }

    #[test]
    fn remove_route_removes_matching_delegation_agent_but_set_route_keeps_it() {
        let root = TempDir::new("killi-route-delegation");
        let path = root.join("config.toml");
        std::fs::write(
            &path,
            "[routes.code]\npurpose = \"old\"\nmodels = [\"p/a\"]\n\n[delegation.agents.code]\nmodels = [\"p/old\"]\n\n[delegation.agents.other]\nmodels = [\"p/keep\"]\n",
        )
        .unwrap();
        let entry = RouteEntry {
            purpose: "new".into(),
            models: vec!["p/b".into()],
            spare: Vec::new(),
            effort: None,
            off: false,
        };
        super::set_route(&path, "code", &entry).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("[delegation.agents.code]"),
            "set_route must leave old delegation tables alone: {text}"
        );
        assert!(text.contains("[delegation.agents.other]"), "{text}");
        super::remove_route(&path, "code").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("[delegation.agents.code]"), "{text}");
        assert!(text.contains("[delegation.agents.other]"), "{text}");
        let config: crate::config::Config = toml::from_str(&text).unwrap();
        assert!(!config.routes.contains_key("code"));
        assert!(!config.delegation.agents.contains_key("code"));
        assert!(config.delegation.agents.contains_key("other"));
    }

    #[test]
    fn route_key_compare_uses_parts_not_joined_text() {
        let root = TempDir::new("killi-route-key-parts");
        let path = root.join("config.toml");
        std::fs::write(
            &path,
            r#"[providers.p]
type = "openai"

[models."routes.code"]
provider = "p"
model = "m"

[routes.code]
purpose = "old"
models = ["p/a"]

[delegation.agents."code.x"]
models = ["p/keep"]

[routes.keep]
purpose = "keep"
models = ["p/k"]
"#,
        )
        .unwrap();
        super::remove_route(&path, "code").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("[routes.code]"), "{text}");
        assert!(text.contains("[models.\"routes.code\"]"), "{text}");
        assert!(text.contains("[delegation.agents.\"code.x\"]"), "{text}");
        assert!(text.contains("[routes.keep]"), "{text}");
        let config: crate::config::Config = toml::from_str(&text).unwrap();
        assert!(!config.routes.contains_key("code"));
        assert!(config.routes.contains_key("keep"));
        assert!(config.models.contains_key("routes.code"));
        assert!(config.delegation.agents.contains_key("code.x"));
    }

    #[test]
    fn remove_route_rejects_missing_route_and_keeps_file() {
        let root = TempDir::new("killi-route-missing");
        let path = root.join("config.toml");
        let original = "[routes.keep]\npurpose = \"k\"\nmodels = [\"p/k\"]\n";
        std::fs::write(&path, original).unwrap();
        let err = super::remove_route(&path, "gone").unwrap_err().to_string();
        assert!(err.contains("gone"), "{err}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    }

    #[test]
    fn hash_inside_value_is_not_treated_as_comment() {
        let root = TempDir::new("killi-route-hash");
        let path = root.join("config.toml");
        std::fs::write(
            &path,
            "[routes.code]\npurpose = \"old\"\nmodels = [\"p/a#2\"]\n",
        )
        .unwrap();
        let entry = RouteEntry {
            purpose: "new".into(),
            models: vec!["p/a#2".into()],
            spare: Vec::new(),
            effort: None,
            off: false,
        };
        super::set_route(&path, "code", &entry).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.matches("#2").count(), 1, "{text}");
        let config: crate::config::Config = toml::from_str(&text).unwrap();
        assert_eq!(config.routes["code"].models, ["p/a#2"]);
        super::set_route(&path, "code", &entry).unwrap();
        let text2 = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text2.matches("#2").count(), 1, "{text2}");
    }

    #[test]
    fn remove_route_changes_only_its_lines_in_a_realistic_config() {
        let root = TempDir::new("killi-route-real");
        let path = root.join("config.toml");
        let original = r#"# my config
default_model = "p/a"

[providers.p]
type = "openai"
api_key = "k"

[models."p/a"]
provider = "p"
model = "a"

# code route
[routes.code]
purpose = "write code"
models = ["p/a", "p/b"]
spare = "p/c"
effort = "high"

# delegation leftover for code
[delegation.agents.code]
models = ["p/old"]

# web route stays
[routes.web]
purpose = "search"
models = ["p/a"]

[delegation.agents.web]
models = ["p/web-old"]

[ui]
theme = "dark"
"#;
        std::fs::write(&path, original).unwrap();
        super::remove_route(&path, "code").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("[routes.code]"), "{text}");
        assert!(!text.contains("write code"), "{text}");
        assert!(!text.contains("[delegation.agents.code]"), "{text}");
        assert!(text.contains("# my config"), "{text}");
        assert!(text.contains("default_model = \"p/a\""), "{text}");
        assert!(text.contains("[providers.p]"), "{text}");
        assert!(text.contains("[models.\"p/a\"]"), "{text}");
        assert!(text.contains("# web route stays"), "{text}");
        assert!(text.contains("[routes.web]"), "{text}");
        assert!(text.contains("purpose = \"search\""), "{text}");
        assert!(text.contains("[delegation.agents.web]"), "{text}");
        assert!(text.contains("[ui]\ntheme = \"dark\""), "{text}");
        let config: crate::config::Config = toml::from_str(&text).unwrap();
        assert!(!config.routes.contains_key("code"));
        assert!(config.routes.contains_key("web"));
        assert!(!config.delegation.agents.contains_key("code"));
        assert!(config.delegation.agents.contains_key("web"));
    }
}
