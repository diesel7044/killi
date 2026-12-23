#[cfg(test)]
use std::fs;
#[cfg(test)]
use std::path::Path;

#[cfg(test)]
use anyhow::{Context, Result};

#[cfg(test)]
use super::text::{line_key, sets_key, table_of, table_spans};
#[cfg(test)]
use crate::config::Config;

#[cfg(test)]
pub(super) fn set_key(
    path: &Path,
    table: &str,
    key: &str,
    line: Option<String>,
    drop_empty: bool,
) -> Result<()> {
    let text =
        fs::read_to_string(path).with_context(|| format!("could not read {}", path.display()))?;
    let spans = table_spans(&text);
    let first = spans
        .iter()
        .find(|(name, _)| header_matches(name, table))
        .map(|(_, span)| span.start);
    let empty = drop_empty
        && spans
            .iter()
            .find(|(name, _)| header_matches(name, table))
            .is_some_and(|(_, span)| {
                !(span.start + 1..span.end).any(|n| {
                    let source = text.lines().nth(n).unwrap_or_default();
                    line_key(source).is_some()
                        && !sets_key(source.trim(), key)
                        && !sets_key(source.trim(), &format!("{table}.{key}"))
                })
            });
    let mut out: Vec<String> = Vec::new();
    let mut header = None;
    let mut line = line;
    let mut written = false;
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
        let replaced = (owner.is_some_and(|name| header_matches(name, table))
            && sets_key(trimmed, key))
            || (dotted && sets_key(trimmed, &format!("{table}.{key}")));
        if replaced {
            if !written && let Some(new) = &line {
                let mut new = if dotted {
                    format!("{table}.{new}")
                } else {
                    new.clone()
                };
                if let Some((_, comment)) = source.split_once('#') {
                    new.push_str(&format!(" #{comment}"));
                }
                line = Some(new);
                written = true;
                if dotted {
                    dotted_at = Some(out.len());
                }
            }
            continue;
        }
        out.push(source.to_string());
    }
    if let Some(line) = line {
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
        out.insert(at, line);
    }
    let new = format!("{}\n", out.join("\n"));
    toml::from_str::<Config>(&new)
        .with_context(|| format!("setting `{table}.{key}` would break the config"))?;
    crate::fs_atomic::write(path, new.as_bytes(), None)
        .with_context(|| format!("could not write {}", path.display()))
}

#[cfg(test)]
fn header_matches(name: &str, table: &str) -> bool {
    if name == table {
        return true;
    }
    let prefix = "routes.";
    match (name.strip_prefix(prefix), table.strip_prefix(prefix)) {
        (Some(name), Some(table)) => unquote(name) == unquote(table),
        _ => false,
    }
}

#[cfg(test)]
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
    use std::fs;

    use crate::test_temp::TempDir;

    #[test]
    fn a_key_replaces_only_its_own_line_and_keeps_comments() {
        let root = TempDir::new("killi-route-key-edit");
        let path = root.join("config.toml");
        fs::write(
            &path,
            "# my config\n[routes.code]\npurpose = \"Writes\" # keep this\noff = false\n",
        )
        .unwrap();

        super::set_key(
            &path,
            "routes.code",
            "purpose",
            Some("purpose = \"Writes code\"".into()),
            true,
        )
        .unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("# my config"), "{text}");
        assert!(
            text.contains("purpose = \"Writes code\" # keep this"),
            "{text}"
        );
        assert!(text.contains("off = false"), "{text}");

        super::set_key(&path, "routes.code", "purpose", None, true).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains("purpose ="), "{text}");
        assert!(text.contains("off = false"), "{text}");
    }
}
