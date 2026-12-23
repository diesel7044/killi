use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

use crate::work;

pub struct Opened {
    pub dir: PathBuf,
    pub created: bool,
}

pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().any(|c| c.is_ascii_alphabetic())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

pub fn open(root: &Path, name: &str) -> Result<Opened> {
    let dir = root.join(name);
    if !dir.is_dir() {
        bail!("no project `{name}` in {}", root.display());
    }
    Ok(Opened {
        dir,
        created: false,
    })
}

pub fn create(root: &Path, name: &str, purpose: &str) -> Result<Opened> {
    if !valid_name(name) {
        bail!("a project name uses plain letters, digits and hyphens only");
    }
    let dir = root.join(name);
    if dir.exists() {
        return open(root, name);
    }
    fs::create_dir(&dir).with_context(|| format!("could not create {}", dir.display()))?;
    let tmp = dir.join("tmp");
    fs::create_dir(&tmp).with_context(|| format!("could not create {}", tmp.display()))?;
    crate::tools::tmp_folder::mark(&tmp)
        .with_context(|| format!("could not hide {} from iCloud", tmp.display()))?;

    for (file, content) in templates(root, name, purpose) {
        let path = dir.join(&file);
        fs::write(&path, content).with_context(|| format!("could not write {}", path.display()))?;
    }
    git(&dir, &["init", "-q"])?;
    let exclude = dir.join(".git/info/exclude");
    if let Some(parent) = exclude.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&exclude, "/tmp/\n.DS_Store\n")?;
    add_to_map(root, name, purpose);
    let mut add = vec!["add".to_string()];
    add.extend(FILES.iter().map(|file| file.to_string()));
    let add: Vec<&str> = add.iter().map(String::as_str).collect();
    git(&dir, &add)?;
    let message = format!("New project {name}");
    if git(&dir, &["commit", "-q", "-m", &message]).is_err() {
        git(
            &dir,
            &[
                "-c",
                "user.name=killi",
                "-c",
                "user.email=killi@localhost",
                "commit",
                "-q",
                "-m",
                &message,
            ],
        )?;
    }
    Ok(Opened { dir, created: true })
}

fn git(dir: &Path, args: &[&str]) -> Result<()> {
    let output = Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .context("git")?;
    if !output.status.success() {
        bail!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(())
}

pub const FILES: [&str; 6] = [
    "README.md",
    "PLAN.md",
    "STATUS.md",
    "CHANGELOG.md",
    "LOG.md",
    "AGENTS.md",
];

fn stamp() -> (String, String) {
    let today = crate::prompt::today();
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let clock = format!("{:02}:{:02}", secs % 86_400 / 3_600, secs % 3_600 / 60);
    let utc = format!("{today} {clock}Z");
    (today, utc)
}

fn fill(template: &str, name: &str) -> String {
    let (today, utc) = stamp();
    template
        .replace("<project>", name)
        .replace("<date>", &today)
        .replace("<UTC>", &utc)
}

pub fn templates(root: &Path, name: &str, purpose: &str) -> Vec<(String, String)> {
    let from_standard = work::standard_file(root)
        .and_then(|path| fs::read_to_string(path).ok())
        .map(|text| parse_templates(&text))
        .unwrap_or_default();
    FILES
        .iter()
        .map(|file| {
            let template = from_standard
                .iter()
                .find(|(known, _)| known.as_str() == *file)
                .map(|(_, text)| text.clone())
                .unwrap_or_else(|| builtin(file, name, purpose));
            let text = fill(&template, name);
            (file.to_string(), text)
        })
        .collect()
}

fn parse_templates(text: &str) -> Vec<(String, String)> {
    let Some(section) = section(text, "## 21.") else {
        return Vec::new();
    };
    let mut found: Vec<(String, String)> = Vec::new();
    let mut waiting: Option<String> = None;
    let mut body: Option<String> = None;
    for line in section.lines() {
        if let Some(content) = &mut body {
            if line.trim_start().starts_with("```") {
                if let Some(name) = waiting.take()
                    && !found.iter().any(|(known, _)| *known == name)
                {
                    found.push((name, content.clone()));
                }
                body = None;
            } else {
                content.push_str(line);
                content.push('\n');
            }
            continue;
        }
        if line.trim_start().starts_with("```") {
            if waiting.is_some() {
                body = Some(String::new());
            }
            continue;
        }
        if let Some(name) = FILES
            .iter()
            .find(|file| line.contains(&format!("`{file}`")))
        {
            waiting = Some(name.to_string());
        }
    }
    found
}

fn section<'a>(text: &'a str, heading: &str) -> Option<&'a str> {
    let start = text.find(heading)?;
    let rest = &text[start..];
    let mut fenced = false;
    let mut offset = 0;
    for line in rest.split_inclusive('\n') {
        if offset > 0 && !fenced && line.starts_with("## ") {
            return Some(&rest[..offset]);
        }
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
        }
        offset += line.len();
    }
    Some(rest)
}

fn builtin(file: &str, name: &str, purpose: &str) -> String {
    let purpose = if purpose.trim().is_empty() {
        "What this project is for is written in PLAN.md."
    } else {
        purpose.trim()
    };
    match file {
        "README.md" => format!(
            "# {name}\n{purpose}\n\n## What it does\n{purpose}\n\n## Install\nSee AGENTS.md; it runs from its source.\n\n## Use\n...\n\n## In this folder\nPlan: PLAN.md | State: STATUS.md | Changes: CHANGELOG.md | Diary: LOG.md | For agents: AGENTS.md\n"
        ),
        "PLAN.md" => format!(
            "# {name} - plan\n\n## What it is\n{purpose}\n\n## Goal\n...\n\n## Steps\n- [ ] ...\n\n## Owner's ideas and requirements\n...\n\n## From the earlier plan\n"
        ),
        "STATUS.md" => format!(
            "# {name} - status\nUpdated: <UTC>\n\n## Now\nJust made.\n\n## Done\n...\n\n## Next\n...\n\n## Waiting\n...\n\n## Not in git\n...\n\n## Over 100 MB\n..."
        ),
        "CHANGELOG.md" => "# Changelog\n\n## <date>\n**Changed**\n- The project was made.\n".to_string(),
        "LOG.md" => format!("- <UTC> | killi | made the project | {purpose}\n"),
        "AGENTS.md" => "## Rules\nFollow ~/Documents/STANDARD.md and the project's own rules.\n\n## Layout\n| Folder | What is here in this project |\n| --- | --- |\n| `tmp/` | Temporary files, hidden from iCloud and git. |\n\n## Where things are\n...\n\n## Build and run\n...\n\n## Exceptions\n...".to_string(),
        _ => String::new(),
    }
}

fn add_to_map(root: &Path, name: &str, purpose: &str) {
    let path = root.join(work::MAP);
    let Ok(text) = fs::read_to_string(&path) else {
        return;
    };
    if text
        .lines()
        .any(|line| line.split(['|', ':', '-']).any(|cell| cell.trim() == name))
    {
        return;
    }
    let lines: Vec<&str> = text.lines().collect();
    let row = map_row(&lines, name, purpose);
    let mut out = lines
        .iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>();
    match row {
        Some((at, line)) => out.insert(at + 1, line),
        None => {
            out.push(String::new());
            out.push(format!(
                "- {name}: {}",
                if purpose.is_empty() { "..." } else { purpose }
            ));
        }
    }
    let _ = fs::write(&path, format!("{}\n", out.join("\n")));
}

fn map_row(lines: &[&str], name: &str, purpose: &str) -> Option<(usize, String)> {
    let is_row = |line: &str| line.trim_start().starts_with('|');
    let tables: Vec<usize> = (0..lines.len().saturating_sub(1))
        .filter(|&i| is_row(lines[i]) && lines[i + 1].contains("---"))
        .collect();
    let header = *tables
        .iter()
        .find(|&&i| {
            let head = lines[i].to_ascii_lowercase();
            head.contains("project") || head.contains("name")
        })
        .or_else(|| tables.first())?;
    let cells = |line: &str| -> Vec<String> {
        line.trim()
            .trim_matches('|')
            .split('|')
            .map(|cell| cell.trim().to_string())
            .collect()
    };
    let columns = cells(lines[header]);
    let end = lines[header..]
        .iter()
        .position(|line| !is_row(line))
        .map(|at| header + at)
        .unwrap_or(lines.len());
    let row: Vec<String> = columns
        .iter()
        .map(|column| {
            let column = column.to_ascii_lowercase();
            if column.contains("project") || column.contains("name") {
                name.to_string()
            } else if column.contains("what")
                || column.contains("does")
                || column.contains("purpose")
            {
                purpose.to_string()
            } else if column.contains("state")
                || column.contains("status")
                || column.contains("alive")
            {
                "alive".to_string()
            } else {
                String::new()
            }
        })
        .collect();
    Some((end.saturating_sub(1), format!("| {} |", row.join(" | "))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_temp::TempDir;

    #[test]
    fn names_are_plain_letters_digits_and_hyphens() {
        assert!(valid_name("killi"));
        assert!(valid_name("killi-2"));
        assert!(!valid_name(""));
        assert!(!valid_name("a/b"));
        assert!(!valid_name("a b"));
        assert!(!valid_name(".hidden"));
        assert!(!valid_name("2026-12-22"));
    }

    #[test]
    fn a_new_project_has_the_six_files_tmp_and_a_first_commit() {
        let dir = TempDir::new("killi-project-new");
        let root = dir.path().join("Documents");
        fs::create_dir_all(&root).unwrap();
        let opened = create(&root, "app", "does things").unwrap();
        assert!(opened.created);
        for file in FILES {
            let path = opened.dir.join(file);
            assert!(path.is_file(), "{}", path.display());
            assert!(
                !fs::read_to_string(&path).unwrap().trim().is_empty(),
                "{file}"
            );
        }
        assert!(
            fs::read_to_string(opened.dir.join("README.md"))
                .unwrap()
                .starts_with("# app")
        );
        assert!(opened.dir.join("tmp").is_dir());
        assert!(opened.dir.join(".git").is_dir());
        assert_eq!(
            fs::read_to_string(opened.dir.join(".git/info/exclude")).unwrap(),
            "/tmp/\n.DS_Store\n"
        );
        let log = Command::new("git")
            .current_dir(&opened.dir)
            .args(["log", "--oneline"])
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&log.stdout).lines().count(), 1);

        let again = create(&root, "app", "other").unwrap();
        assert!(!again.created);
    }

    #[test]
    fn an_existing_project_is_opened_and_a_missing_one_is_an_error() {
        let dir = TempDir::new("killi-project-open");
        fs::create_dir_all(dir.path().join("app")).unwrap();
        let opened = open(dir.path(), "app").unwrap();
        assert!(!opened.created);
        assert_eq!(opened.dir, dir.path().join("app"));
        assert!(open(dir.path(), "nope").is_err());
    }

    #[test]
    fn templates_come_from_standard_and_fall_back_to_builtin() {
        let dir = TempDir::new("killi-project-templates");
        let root = dir.path();
        let text = "# Standard\n\n## 21. Templates\n\n`README.md`:\n```\n# <project>\n```\n\n`AGENTS.md`:\n```\n## Rules\nmine\n```\n\n## 22. Next\n";
        fs::write(root.join(work::STANDARD), text).unwrap();
        let found = templates(root, "app", "purpose");
        let readme = found
            .iter()
            .find(|(name, _)| name.as_str() == "README.md")
            .unwrap();
        assert_eq!(readme.1, "# app\n");
        let agents = found
            .iter()
            .find(|(name, _)| name.as_str() == "AGENTS.md")
            .unwrap();
        assert_eq!(agents.1, "## Rules\nmine\n");
        let plan = found
            .iter()
            .find(|(name, _)| name.as_str() == "PLAN.md")
            .unwrap();
        assert!(plan.1.starts_with("# app - plan"));
    }

    #[test]
    fn the_map_gets_a_row_in_its_table() {
        let dir = TempDir::new("killi-project-map");
        let root = dir.path();
        fs::write(
            root.join(work::MAP),
            "# Projects\n\n| Project | What it does | State |\n| --- | --- | --- |\n| old | things | alive |\n\n## Other\n",
        )
        .unwrap();
        add_to_map(root, "app", "does things");
        let text = fs::read_to_string(root.join(work::MAP)).unwrap();
        assert!(text.contains("| app | does things | alive |"), "{text}");
        assert!(text.contains("| old | things | alive |"), "{text}");
        assert!(text.contains("## Other"), "{text}");
    }

    #[test]
    fn a_new_project_gets_a_line_in_the_map() {
        let dir = TempDir::new("killi-project-new-map");
        let root = dir.path();
        fs::write(
            root.join(work::MAP),
            "# Projects\n\n| Project | What it does |\n| --- | --- |\n",
        )
        .unwrap();
        create(root, "app", "does things").unwrap();
        let text = fs::read_to_string(root.join(work::MAP)).unwrap();
        assert!(text.contains("| app | does things |"), "{text}");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_new_projects_tmp_is_marked_for_icloud() {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let dir = TempDir::new("killi-project-mark");
        let opened = create(dir.path(), "app", "").unwrap();
        let tmp = opened.dir.join("tmp");
        let name = CString::new(crate::tools::tmp_folder::ICLOUD_MARK).unwrap();
        let path = CString::new(tmp.as_os_str().as_bytes()).unwrap();
        // SAFETY: both pointers come from live CStrings.
        let size =
            unsafe { libc::getxattr(path.as_ptr(), name.as_ptr(), std::ptr::null_mut(), 0, 0, 0) };
        assert_eq!(size, 0, "{} is marked", tmp.display());
    }
}
