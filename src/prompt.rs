use std::fs;
use std::path::{Path, PathBuf};

use crate::config::{home, killi_home, place};
use crate::skills::Skills;

pub const DEFAULT: &str = include_str!("prompt/system.md");

pub struct SystemPrompt {
    pub text: String,
    pub instruction_files: Vec<PathBuf>,

    pub instruction_tokens: usize,
}

#[cfg(test)]
pub fn build(cwd: &Path, skills: &Skills, guidance: &str, memory: &[String]) -> SystemPrompt {
    build_at(cwd, skills, guidance, memory, None)
}

pub fn build_at(
    cwd: &Path,
    skills: &Skills,
    guidance: &str,
    memory: &[String],
    work_root: Option<&Path>,
) -> SystemPrompt {
    let mut text = format!(
        "{}\n\n# Environment\n- Working directory: {}\n- Each bash call starts a fresh shell in the working directory; `cd` doesn't carry over to the next call.\n- The first line of each result says on which machine and system the command ran; use that system's commands.\n",
        guidance.trim_end(),
        cwd.display(),
    );
    let listing = top_level(cwd);
    if !listing.is_empty() {
        text.push_str(&format!("- Top of the working directory: {listing}\n"));
    }
    if let Some(root) = work_root {
        text.push('\n');
        text.push_str(&crate::work::root_prompt(root));
    }
    let files = instruction_files(cwd);
    let mut instructions = String::new();
    for (path, content) in &files {
        instructions.push_str(&format!(
            "\n<file path=\"{}\">\n{}\n</file>\n",
            path.display(),
            content.trim()
        ));
    }
    if !files.is_empty() {
        text.push_str(
            "\n# Instructions\nThe files below hold the user's and the project's standing instructions. Follow them; the user's messages in this conversation take precedence.\n",
        );
        text.push_str(&instructions);
    }
    text.push_str(&crate::memory::section(memory));
    text.push_str(&skills.prompt_section());
    SystemPrompt {
        text,
        instruction_files: files.into_iter().map(|(path, _)| path).collect(),
        instruction_tokens: instructions.len().div_ceil(4),
    }
}

fn top_level(cwd: &Path) -> String {
    const MAX: usize = 50;
    let mut names: Vec<String> = ignore::WalkBuilder::new(cwd)
        .max_depth(Some(1))
        .hidden(false)
        .filter_entry(|e| e.file_name() != ".git")
        .build()
        .flatten()
        .filter(|e| e.depth() == 1)
        .map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if e.file_type().is_some_and(|t| t.is_dir()) {
                format!("{name}/")
            } else {
                name
            }
        })
        .collect();
    names.sort();
    let more = names.len().saturating_sub(MAX);
    names.truncate(MAX);
    let mut listing = names.join(", ");
    if more > 0 {
        listing.push_str(&format!(" and {more} more"));
    }
    listing
}

fn instruction_files(cwd: &Path) -> Vec<(PathBuf, String)> {
    instruction_files_in(cwd, &killi_home(), &home(), place::env_set())
}

fn instruction_files_in(
    cwd: &Path,
    killi: &Path,
    home: &Path,
    profile_asked: bool,
) -> Vec<(PathBuf, String)> {
    let mut found = Vec::new();
    let profile = first_existing(killi, &["AGENTS.md", "agents.md"]);
    if !(profile_asked && profile.is_some())
        && let Some(global) = first_existing(&home.join(".agents"), &["AGENTS.md", "agents.md"])
    {
        push_nonempty(
            &mut found,
            global.clone(),
            fs::read_to_string(&global).unwrap_or_default(),
        );
    }
    if let Some(profile) = profile {
        push_nonempty(
            &mut found,
            profile.clone(),
            fs::read_to_string(&profile).unwrap_or_default(),
        );
    }
    let root = cwd
        .ancestors()
        .find(|dir| dir.join(".git").exists())
        .unwrap_or(cwd);
    let mut chain: Vec<&Path> = cwd
        .ancestors()
        .take_while(|dir| dir.starts_with(root))
        .collect();
    chain.reverse();
    for dir in chain {
        if let Some(agents) = first_existing(dir, &["AGENTS.md", "agents.md"]) {
            push_nonempty(
                &mut found,
                agents.clone(),
                fs::read_to_string(&agents).unwrap_or_default(),
            );
        } else if let Some(claude) = first_existing(dir, &["CLAUDE.md"]) {
            push_nonempty(
                &mut found,
                claude.clone(),
                expand_imports(dir, &fs::read_to_string(&claude).unwrap_or_default()),
            );
        }
    }
    found
}

fn first_existing(dir: &Path, names: &[&str]) -> Option<PathBuf> {
    names
        .iter()
        .map(|name| dir.join(name))
        .find(|path| path.is_file())
}

fn push_nonempty(found: &mut Vec<(PathBuf, String)>, path: PathBuf, content: String) {
    let canonical = fs::canonicalize(&path).unwrap_or(path);
    if !content.trim().is_empty() && !found.iter().any(|(seen, _)| *seen == canonical) {
        found.push((canonical, content));
    }
}

fn expand_imports(dir: &Path, text: &str) -> String {
    text.lines()
        .map(|line| match line.trim().strip_prefix('@') {
            Some(target) if !target.is_empty() && !target.contains(char::is_whitespace) => {
                let path = match target.strip_prefix("~/") {
                    Some(rest) => home().join(rest),
                    None => dir.join(target),
                };
                fs::read_to_string(path).unwrap_or_else(|_| line.to_string())
            }
            _ => line.to_string(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(crate) fn today() -> String {
    // SAFETY: `time` and `localtime_r` only write to the locals passed in.
    let tm = unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&now, &mut tm);
        tm
    };
    format!(
        "{:04}-{:02}-{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday
    )
}

#[derive(Clone, Default)]
pub struct Instructions {
    root: PathBuf,
    known: std::collections::HashSet<PathBuf>,
    found: Vec<String>,
    loaded: Vec<(PathBuf, Option<std::time::SystemTime>)>,

    memory: (PathBuf, Option<std::time::SystemTime>),
}

impl Instructions {
    pub fn new(cwd: &Path, loaded: &[PathBuf], memory: &Path) -> Self {
        let root = cwd
            .ancestors()
            .find(|dir| dir.join(".git").exists())
            .unwrap_or(cwd)
            .to_path_buf();
        Self {
            root,
            known: loaded.iter().cloned().collect(),
            found: Vec::new(),
            loaded: loaded.iter().map(|p| (p.clone(), modified(p))).collect(),
            memory: (memory.to_path_buf(), modified(memory)),
        }
    }

    pub fn touched(&mut self, path: &Path) {
        let Ok(relative) = path.strip_prefix(&self.root) else {
            return;
        };
        let mut dir = self.root.clone();
        for part in relative.parent().into_iter().flat_map(Path::components) {
            dir.push(part);
            let Some(file) = first_existing(&dir, &["AGENTS.md", "agents.md", "CLAUDE.md"]) else {
                continue;
            };
            let file = fs::canonicalize(&file).unwrap_or(file);
            if self.known.insert(file.clone()) && path != file {
                self.found.push(file.display().to_string());
            }
        }
    }

    pub fn take_found(&mut self) -> Vec<String> {
        std::mem::take(&mut self.found)
    }

    pub fn forget_told(&mut self) {
        self.known = self
            .loaded
            .iter()
            .map(|(path, _)| path.clone())
            .chain(self.found.iter().map(PathBuf::from))
            .collect();
    }

    pub fn changed(&mut self) -> Vec<String> {
        let mut changed = Vec::new();
        for (path, seen) in &mut self.loaded {
            let now = modified(path);
            if now != *seen {
                *seen = now;
                changed.push(path.display().to_string());
            }
        }
        changed
    }

    pub fn memory_changed(&mut self) -> bool {
        let now = modified(&self.memory.0);
        if now != self.memory.1 {
            self.memory.1 = now;
            true
        } else {
            false
        }
    }

    pub fn refresh_memory(&mut self) {
        self.memory.1 = modified(&self.memory.0);
    }
}

fn modified(path: &Path) -> Option<std::time::SystemTime> {
    fs::metadata(path).and_then(|m| m.modified()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_prompt_leaves_the_system_to_each_command_result() {
        let dir = std::env::temp_dir().join(format!("killi-env-os-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let prompt = build(&dir, &Skills::default(), DEFAULT, &[]);
        assert!(
            !prompt.text.contains("Operating system:"),
            "{}",
            prompt.text
        );
        assert!(
            prompt.text.contains(
                "The first line of each result says on which machine and system the command ran; use that system's commands."
            ),
            "{}",
            prompt.text
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_environment_carries_no_baked_date() {
        let dir = std::env::temp_dir().join(format!("killi-env-date-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let prompt = build(&dir, &Skills::default(), "guide", &[]);
        assert!(
            prompt.text.contains("# Environment\n- Working directory: "),
            "{}",
            prompt.text
        );
        let guidance = prompt
            .text
            .split("# Environment")
            .next()
            .unwrap_or_default();
        assert!(
            !guidance.contains(&today()),
            "a date baked into the fixed prompt would go stale: {guidance}"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn top_level_lists_entries_and_skips_ignored_ones() {
        let root = std::env::temp_dir().join(format!("killi-listing-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("target")).unwrap();
        fs::write(root.join(".gitignore"), "target/\n").unwrap();
        fs::write(root.join("Cargo.toml"), "").unwrap();
        assert_eq!(top_level(&root), ".gitignore, Cargo.toml, src/");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn nested_agents_files_are_found_once() {
        let root = std::env::temp_dir().join(format!("killi-nested-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::create_dir_all(root.join("web/src")).unwrap();
        fs::write(root.join("web/AGENTS.md"), "use pnpm").unwrap();
        let mut instructions = Instructions::new(&root, &[], &root.join("memory.md"));
        instructions.touched(&root.join("web/src/app.ts"));
        instructions.touched(&root.join("web/src/other.ts"));
        let found = instructions.take_found();
        assert_eq!(found.len(), 1);
        assert!(found[0].ends_with("web/AGENTS.md"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn memory_follows_the_instructions_and_leaves_no_section_when_empty() {
        let dir = std::env::temp_dir().join(format!("killi-memory-prompt-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("AGENTS.md"), "be terse").unwrap();
        let skills = Skills::default();
        let prompt = build(&dir, &skills, "guide", &["Uses pnpm".to_string()]);
        assert!(
            prompt.text.contains("# Memory\n") && prompt.text.contains("- Uses pnpm"),
            "{}",
            prompt.text
        );
        let instructions = prompt.text.find("# Instructions").unwrap();
        let memory = prompt.text.find("# Memory").unwrap();
        assert!(instructions < memory, "memory follows the instructions");
        let empty = build(&dir, &skills, "guide", &[]);
        assert!(!empty.text.contains("# Memory"), "{}", empty.text);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_memory_change_is_noticed_once_and_a_write_by_this_session_is_not() {
        let dir = std::env::temp_dir().join(format!("killi-memory-watch-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let memory = dir.join("memory.md");
        let mut instructions = Instructions::new(&dir, &[], &memory);
        assert!(!instructions.memory_changed());
        fs::write(&memory, "- Uses pnpm\n").unwrap();
        assert!(instructions.memory_changed());
        assert!(!instructions.memory_changed());
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(&memory, "- Uses pnpm, never npm\n").unwrap();
        instructions.refresh_memory();
        assert!(!instructions.memory_changed());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_killi_folder_agents_file_is_read_and_can_replace_the_agents_one() {
        let dir = std::env::temp_dir().join(format!("killi-prompt-profile-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let (home, killi, work) = (dir.join("home"), dir.join("profile"), dir.join("work"));
        fs::create_dir_all(home.join(".agents")).unwrap();
        fs::create_dir_all(&killi).unwrap();
        fs::create_dir_all(&work).unwrap();
        fs::write(home.join(".agents/AGENTS.md"), "machine rule").unwrap();
        fs::write(killi.join("AGENTS.md"), "profile rule").unwrap();
        let text = |files: Vec<(PathBuf, String)>| {
            files.into_iter().map(|(_, text)| text).collect::<String>()
        };
        let profile = text(instruction_files_in(&work, &killi, &home, true));
        assert!(profile.contains("profile rule"), "{profile}");
        assert!(!profile.contains("machine rule"), "{profile}");
        let both = text(instruction_files_in(&work, &killi, &home, false));
        assert!(both.contains("profile rule"), "{both}");
        assert!(both.contains("machine rule"), "{both}");
        let no_profile = text(instruction_files_in(&work, &dir.join("empty"), &home, true));
        assert!(no_profile.contains("machine rule"), "{no_profile}");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_work_folder_root_is_described_only_there() {
        let dir = std::env::temp_dir().join(format!("killi-prompt-work-{}", std::process::id()));
        fs::create_dir_all(dir.join("app")).unwrap();
        let at_root = build_at(&dir, &Skills::default(), "guide", &[], Some(&dir));
        assert!(
            at_root.text.contains("folder of projects"),
            "{}",
            at_root.text
        );
        let in_project = build_at(&dir.join("app"), &Skills::default(), "guide", &[], None);
        assert!(
            !in_project.text.contains("folder of projects"),
            "{}",
            in_project.text
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn claude_md_imports_are_expanded() {
        let dir = std::env::temp_dir().join(format!("killi-prompt-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("RULES.md"), "be terse").unwrap();
        assert_eq!(
            expand_imports(&dir, "intro\n@RULES.md\n@missing.md"),
            "intro\nbe terse\n@missing.md"
        );
        fs::remove_dir_all(dir).unwrap();
    }
}
