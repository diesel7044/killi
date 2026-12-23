use std::cell::RefCell;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::SystemTime;

use serde_json::Value;

use crate::llm::ToolCall;
use crate::tools::{self, Opened, route};

type Apps = Rc<dyn Fn() -> BTreeSet<String>>;

const MAX_ITEMS: usize = 8;

const NAMED_BUDGET: usize = 200;

const BUILD_OR_CACHE: [&str; 18] = [
    "target",
    "node_modules",
    ".git",
    "__pycache__",
    ".cache",
    "Caches",
    ".cargo",
    ".rustup",
    ".npm",
    ".gradle",
    "build",
    "dist",
    ".venv",
    "venv",
    "site-packages",
    ".next",
    ".turbo",
    "DerivedData",
];

pub(super) const CLEAN_UP: &str = "Close what you opened and no longer need, stop what nothing needs, unmount disks, and move files you no longer need to the Trash (never delete them for good). This note is about what this session opened itself: never close an app or window that the user or another agent opened. Keep what the user asked for and say in your answer what you kept.";

pub(super) struct Leftovers {
    since: SystemTime,
    cwd: PathBuf,
    opened: Rc<RefCell<Opened>>,
    lister: Apps,
    mounts_before: Option<BTreeSet<String>>,
    checked: bool,
}

impl Leftovers {
    pub(super) fn start(ctx: &tools::Context) -> Self {
        #[cfg(test)]
        let lister: Apps = Rc::new(BTreeSet::new);
        #[cfg(not(test))]
        let lister: Apps = Rc::new(running_apps);
        Self {
            since: SystemTime::now(),
            cwd: ctx.cwd(),
            opened: ctx.opened.clone(),
            lister,
            mounts_before: None,
            checked: false,
        }
    }

    pub(super) fn watch(&mut self, calls: &[(String, ToolCall)], cwd: &Path) {
        self.cwd = cwd.to_path_buf();
        if calls
            .iter()
            .any(|(_, call)| opens_app(call) || closes_app(call))
        {
            self.opened.borrow_mut().apps_before = Some((self.lister)());
        }
        if calls.iter().any(|(_, call)| changes_mounts(call)) && self.mounts_before.is_none() {
            self.mounts_before = Some(mounted_volumes());
        }
        let mut opened = self.opened.borrow_mut();
        for (_, call) in calls {
            if opened.files.len() >= NAMED_BUDGET {
                break;
            }
            opened.files.extend(named_paths(call, cwd));
        }
    }

    pub(super) fn done(&mut self) {
        let before = self.opened.borrow_mut().apps_before.take();
        if let Some(before) = before {
            let now = (self.lister)();
            self.opened
                .borrow_mut()
                .apps
                .extend(now.difference(&before).cloned());
        }
        if let Some(before) = self.mounts_before.take() {
            let now = mounted_volumes();
            self.opened
                .borrow_mut()
                .disks
                .extend(now.difference(&before).cloned());
        }
    }

    pub(super) fn note(&mut self, mut running: Vec<String>) -> Option<String> {
        if self.checked {
            return None;
        }
        self.checked = true;
        let opened = self.opened.borrow();
        let mut items = Vec::new();
        if !opened.apps.is_empty() {
            let now = (self.lister)();
            items.extend(
                opened
                    .apps
                    .iter()
                    .filter(|app| now.contains(*app))
                    .map(|app| format!("{app} is still open")),
            );
        }
        if !opened.disks.is_empty() {
            let now = mounted_volumes();
            items.extend(
                opened
                    .disks
                    .iter()
                    .filter(|disk| now.contains(*disk))
                    .map(|disk| format!("{disk} is still mounted")),
            );
        }
        items.extend(
            self.new_files(&opened)
                .iter()
                .map(|file| format!("{} is still there", file.display())),
        );
        running.sort();
        items.extend(running);
        if items.is_empty() {
            return None;
        }
        items.truncate(MAX_ITEMS);
        Some(format!(
            "&lt;system-reminder>This turn left these behind:\n{}\n{CLEAN_UP}&lt;/system-reminder>",
            items.join("\n")
        ))
    }

    fn new_files(&self, opened: &Opened) -> Vec<PathBuf> {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let zones = [
            self.cwd.join("tmp"),
            PathBuf::from("/tmp"),
            std::env::temp_dir(),
        ];
        let mut found: Vec<PathBuf> = opened
            .files
            .iter()
            .filter(|path| in_zone(path, &zones, home.as_deref()))
            .filter(|path| !build_or_cache(path))
            .filter(|path| made_since(path, self.since))
            .cloned()
            .collect();
        found.sort();
        found.dedup();
        let mut kept: Vec<PathBuf> = Vec::new();
        for path in found {
            if !kept
                .iter()
                .any(|other| path != *other && path.starts_with(other))
            {
                kept.push(path);
            }
        }
        kept
    }
}

fn in_zone(path: &Path, zones: &[PathBuf], home: Option<&Path>) -> bool {
    if zones.iter().any(|zone| path.starts_with(zone)) {
        return true;
    }
    home.is_some_and(|home| path.parent() == Some(home))
}

fn build_or_cache(path: &Path) -> bool {
    path.components().any(|part| {
        part.as_os_str()
            .to_str()
            .is_some_and(|name| BUILD_OR_CACHE.contains(&name))
    })
}

fn made_since(path: &Path, since: SystemTime) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    meta.created()
        .or_else(|_| meta.modified())
        .is_ok_and(|made| made >= since)
}

fn named_paths(call: &ToolCall, cwd: &Path) -> Vec<PathBuf> {
    let Ok(args) = serde_json::from_str::<Value>(&call.arguments) else {
        return Vec::new();
    };
    match call.name.as_str() {
        route::WRITE | route::EDIT => args
            .get("path")
            .and_then(Value::as_str)
            .map(|path| vec![resolve(path, cwd)])
            .unwrap_or_default(),
        route::BASH => words(args["command"].as_str().unwrap_or_default())
            .iter()
            .filter(|word| !word.starts_with('-'))
            .filter(|word| !word.contains('*') && !word.contains('?') && !word.contains("$("))
            .map(|word| resolve(word, cwd))
            .collect(),
        _ => Vec::new(),
    }
}

fn resolve(word: &str, cwd: &Path) -> PathBuf {
    let word = match word.split_once('=') {
        Some((left, right)) if left.starts_with('-') => right,
        _ => word,
    };
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let tmp = std::env::temp_dir();
    let home = home.as_deref().unwrap_or(Path::new(""));
    for (prefix, base) in [
        ("${TMPDIR}", tmp.as_path()),
        ("$TMPDIR", tmp.as_path()),
        ("${HOME}", home),
        ("$HOME", home),
        ("~", home),
    ] {
        if let Some(rest) = word.strip_prefix(prefix) {
            let rest = rest.strip_prefix('/').unwrap_or(rest);
            return base.join(rest);
        }
    }
    let path = Path::new(word);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    }
}

fn words(command: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut quote: Option<char> = None;
    for c in command.chars() {
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                } else {
                    word.push(c);
                }
            }
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c.is_whitespace()
                || matches!(c, ';' | '|' | '&' | '(' | ')' | '<' | '>' | '`') =>
            {
                if !word.is_empty() {
                    out.push(std::mem::take(&mut word));
                }
            }
            None => word.push(c),
        }
    }
    if !word.is_empty() {
        out.push(word);
    }
    out
}

fn opens_app(call: &ToolCall) -> bool {
    let Ok(args) = serde_json::from_str::<Value>(&call.arguments) else {
        return false;
    };
    if call.name == route::BASH {
        return starts_app(args["command"].as_str().unwrap_or_default());
    }
    #[cfg(target_os = "macos")]
    if call.name == route::SKYDIVE {
        return matches!(
            args["action"].as_str(),
            Some("click" | "double_click" | "right_click" | "type" | "key" | "drag")
        );
    }
    false
}

fn changes_mounts(call: &ToolCall) -> bool {
    if call.name != route::BASH {
        return false;
    }
    let Ok(args) = serde_json::from_str::<Value>(&call.arguments) else {
        return false;
    };
    let command = args["command"]
        .as_str()
        .unwrap_or_default()
        .to_ascii_lowercase();
    command.contains("mount") || command.contains("hdiutil") || command.contains("diskutil")
}

fn starts_app(command: &str) -> bool {
    let text = command.to_ascii_lowercase();
    text.contains("osascript")
        || text.contains("launchctl")
        || text.contains(".app")
        || text
            .split(|c: char| {
                c.is_whitespace() || matches!(c, ';' | '&' | '|' | '(' | ')' | '$' | '`')
            })
            .any(|word| word == "open" || word.ends_with("/open"))
}

pub(super) fn hold(opened: &mut Opened, call: &ToolCall) -> Option<String> {
    let before = opened.apps_before.clone()?;
    let (_, closing) = app_uses(call);
    let key = format!("{} {}", call.name, call.arguments).to_ascii_lowercase();
    if opened.held.contains(&key) {
        return None;
    }
    for name in closing {
        if listed(&before, &name) && !ours(opened, &name) {
            opened.held.insert(key);
            return Some(format!(
                "{name} was open before this session. Close it only if the user asked for that; if so, run the command again."
            ));
        }
    }
    None
}

pub(super) fn already_open_note(opened: &Opened, call: &ToolCall) -> Option<String> {
    let before = opened.apps_before.as_ref()?;
    let (named, _) = app_uses(call);
    named.into_iter().find_map(|name| {
        (listed(before, &name) && !ours(opened, &name)).then(|| {
            format!("[{name} was already open before this session used it: leave it open]")
        })
    })
}

fn listed(apps: &BTreeSet<String>, name: &str) -> bool {
    apps.iter().any(|app| app.eq_ignore_ascii_case(name))
}

fn ours(opened: &Opened, name: &str) -> bool {
    opened.apps.iter().any(|app| app.eq_ignore_ascii_case(name))
}

fn app_uses(call: &ToolCall) -> (Vec<String>, Vec<String>) {
    if call.name != route::BASH {
        return (Vec::new(), Vec::new());
    }
    let Ok(args) = serde_json::from_str::<Value>(&call.arguments) else {
        return (Vec::new(), Vec::new());
    };
    let command = args["command"].as_str().unwrap_or_default();
    let text = command.to_ascii_lowercase();
    let closing = text.contains("quit") || text.contains("kill");
    let mut opened = Vec::new();
    let mut closed = Vec::new();
    let words = words(command);
    for (at, word) in words.iter().enumerate() {
        let lower = word.to_ascii_lowercase();
        if lower == "open" || lower.ends_with("/open") {
            let mut i = at + 1;
            while i < words.len() {
                let arg = &words[i];
                if arg == "-a" || arg == "-b" {
                    if let Some(name) = words.get(i + 1) {
                        opened.push(app_name(name, arg == "-b"));
                    }
                    break;
                }
                if arg.starts_with('-') {
                    i += 1;
                    continue;
                }
                if let Some(name) = app_path(arg) {
                    opened.push(name);
                }
                break;
            }
        } else if lower == "killall" || lower == "pkill" {
            if let Some(name) = words[at + 1..].iter().find(|word| !word.starts_with('-')) {
                closed.push(clean(name));
            }
        } else if let Some(name) = app_path(word) {
            opened.push(name);
        }
    }
    if (text.contains("osascript") || text.contains("quit") || text.contains("kill"))
        && let Ok(re) = regex::Regex::new(r#"(?i)(?:application|app)\s+["']([^"']+)["']"#)
    {
        for cap in re.captures_iter(command) {
            let name = cap[1].trim().to_string();
            if name.is_empty() {
                continue;
            }
            if closing {
                closed.push(name);
            } else {
                opened.push(name);
            }
        }
    }
    (dedup(opened), dedup(closed))
}

fn closes_app(call: &ToolCall) -> bool {
    !app_uses(call).1.is_empty()
}

fn app_name(word: &str, bundle: bool) -> String {
    if bundle {
        word.rsplit('.').next().unwrap_or(word).to_string()
    } else {
        app_path(word).unwrap_or_else(|| clean(word))
    }
}

fn app_path(word: &str) -> Option<String> {
    let at = word.to_ascii_lowercase().find(".app")?;
    let path = &word[..at + 4];
    let name = path.rsplit('/').next().unwrap_or(path);
    Some(name[..name.len() - 4].to_string())
}

fn clean(word: &str) -> String {
    app_path(word).unwrap_or_else(|| word.rsplit('/').next().unwrap_or(word).to_string())
}

fn dedup(mut names: Vec<String>) -> Vec<String> {
    names.retain(|name| !name.is_empty());
    let mut kept: Vec<String> = Vec::new();
    for name in names {
        if !kept.iter().any(|other| other.eq_ignore_ascii_case(&name)) {
            kept.push(name);
        }
    }
    kept
}

#[cfg_attr(test, allow(dead_code))]
fn running_apps() -> BTreeSet<String> {
    #[cfg(target_os = "macos")]
    {
        let Ok(output) = std::process::Command::new("lsappinfo")
            .arg("list")
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
        else {
            return BTreeSet::new();
        };
        parse_apps(&String::from_utf8_lossy(&output.stdout))
    }
    #[cfg(not(target_os = "macos"))]
    {
        BTreeSet::new()
    }
}

fn parse_apps(text: &str) -> BTreeSet<String> {
    fn keep(name: &mut Option<String>, background: &mut bool, apps: &mut BTreeSet<String>) {
        if let Some(name) = name.take()
            && !std::mem::take(background)
        {
            apps.insert(name);
        }
    }
    let mut apps = BTreeSet::new();
    let mut name = None;
    let mut background = false;
    for line in text.lines() {
        let line = line.trim_start();
        if let Some((head, rest)) = line.split_once(") ")
            && head.chars().all(|c| c.is_ascii_digit())
        {
            keep(&mut name, &mut background, &mut apps);
            name = rest
                .strip_prefix('"')
                .and_then(|rest| rest.split_once('"'))
                .map(|(name, _)| name.to_string());
        } else if line.contains("type=\"BackgroundOnly\"") {
            background = true;
        }
    }
    keep(&mut name, &mut background, &mut apps);
    apps
}

fn mounted_volumes() -> BTreeSet<String> {
    std::fs::read_dir("/Volumes")
        .map(|entries| {
            entries
                .flatten()
                .filter_map(|entry| entry.file_name().into_string().ok())
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests;
