use super::*;

pub(super) fn glob_blocking(cwd: &Path, root: &Path, args: &Value) -> Output {
    glob_with(cwd, root, args, max_files(), max_bytes(), max_scan_files())
}

#[cfg(test)]
pub(super) fn glob_upstream(cwd: &Path, root: &Path, args: &Value) -> Output {
    glob_with(
        cwd,
        root,
        args,
        MAX_FILES,
        crate::tools::MAX_BYTES,
        MAX_SCAN_FILES,
    )
}

fn glob_with(
    cwd: &Path,
    root: &Path,
    args: &Value,
    file_cap: usize,
    bytes_cap: usize,
    scan_cap: usize,
) -> Output {
    let Some(pattern) = args.get("pattern").and_then(Value::as_str) else {
        return Output::error("glob needs `pattern`.");
    };
    let matcher = match GlobBuilder::new(pattern).literal_separator(true).build() {
        Ok(glob) => glob.compile_matcher(),
        Err(e) => return Output::error(format!("Invalid glob `{pattern}`: {e}")),
    };
    let walk = match walker(root, None) {
        Ok(walk) => walk,
        Err(message) => return Output::error(message),
    };
    let mut found = Vec::new();
    let mut capped = false;
    let mut errors = SearchErrors::default();
    let mut dataless = super::SkippedDataless::default();
    let mut scanned = 0;
    let mut scan_limited = false;
    let (max_files, max_scan_files) = (file_cap, scan_cap);
    for entry in walk {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                let path = walk_error_path(&error).unwrap_or(root).to_path_buf();
                errors.record(cwd, &path, error);
                continue;
            }
        };
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        if scanned == max_scan_files {
            scan_limited = true;
            break;
        }
        scanned += 1;
        let relative = entry.path().strip_prefix(root).unwrap_or(entry.path());
        if !matcher.is_match(relative) {
            continue;
        }
        let metadata = match entry.metadata() {
            Ok(metadata) => metadata,
            Err(error) => {
                errors.record(cwd, entry.path(), error);
                continue;
            }
        };
        if super::super::dataless(&metadata) {
            dataless.record(cwd, entry.path());
            continue;
        }
        if found.len() == max_files {
            capped = true;
            break;
        }
        found.push(
            entry
                .path()
                .strip_prefix(cwd)
                .unwrap_or(entry.path())
                .display()
                .to_string(),
        );
    }
    let incomplete = scan_limited || errors.count > 0 || dataless.count > 0;
    if found.is_empty() {
        let mut text = format!(
            "No files match `{pattern}` under {}.",
            display_root(cwd, root)
        );
        if scan_limited {
            text.push_str(&format!("\n[Search incomplete: internal {max_scan_files} files scan limit reached; narrow the pattern or path.]"));
        }
        if let Some(note) = errors.note() {
            text.push_str(&format!("\n[{note}]"));
        }
        if let Some(note) = dataless.note() {
            text.push_str(&format!("\n[{note}]"));
        }
        return if incomplete {
            Output::error(text)
        } else {
            Output::ok(text)
        };
    }
    let mut out = String::new();
    let mut shown = 0;
    let max_bytes = bytes_cap;
    for name in &found {
        if out.len().saturating_add(name.len().saturating_add(1)) > max_bytes {
            break;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(name);
        shown += 1;
    }
    let count = found.len();
    if shown < count {
        let total = if capped {
            format!("the first {count}")
        } else {
            count.to_string()
        };
        out.push_str(&format!(
            "\n[{}KB limit reached; showing {shown} of {total} matches. Refine the pattern or path.]",
            max_bytes / 1024
        ));
    }
    if capped {
        out.push_str(&format!(
            "\n[{max_files} results limit reached; narrow the pattern or path.]"
        ));
    }
    if scan_limited {
        out.push_str(&format!("\n[Search incomplete: internal {max_scan_files} files scan limit reached; narrow the pattern or path.]"));
    }
    if let Some(note) = errors.note() {
        out.push_str(&format!("\n[{note}]"));
    }
    if let Some(note) = dataless.note() {
        out.push_str(&format!("\n[{note}]"));
    }
    Output::ok(out).brief(format!(
        "{count}{} file{}",
        if capped { "+" } else { "" },
        if count == 1 { "" } else { "s" }
    ))
}

fn display_root(cwd: &Path, root: &Path) -> String {
    match root.strip_prefix(cwd) {
        Ok(relative) if relative.as_os_str().is_empty() => ".".into(),
        Ok(relative) => relative.display().to_string(),
        Err(_) => root.display().to_string(),
    }
}
