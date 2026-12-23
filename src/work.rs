use std::path::{Path, PathBuf};

use crate::config::Config;

pub const MAP: &str = "PROJECTS.md";
pub const STANDARD: &str = "STANDARD.md";

pub fn expand(path: &str) -> PathBuf {
    match path.strip_prefix("~/") {
        Some(rest) => crate::config::home().join(rest),
        None => PathBuf::from(path),
    }
}

pub fn root(config: &Config) -> Option<PathBuf> {
    match config.work.folder.as_deref() {
        Some(folder) if folder.trim().is_empty() => None,
        Some(folder) => {
            let path = expand(folder.trim());
            path.is_dir().then_some(path)
        }
        None => {
            let documents = crate::config::home().join("Documents");
            documents.is_dir().then_some(documents)
        }
    }
}

pub fn same(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

pub fn root_if(cwd: &Path, config: &Config) -> Option<PathBuf> {
    root(config).filter(|root| same(cwd, root))
}

pub fn start_folder(cwd: &Path, config: &Config) -> PathBuf {
    let Some(root) = root(config) else {
        return cwd.to_path_buf();
    };
    let home = crate::config::home();
    let killi = crate::config::killi_home();
    let loose = cwd == home.as_path() || cwd == Path::new("/") || cwd.starts_with(&killi);
    if loose { root } else { cwd.to_path_buf() }
}

pub fn map_file(root: &Path) -> Option<PathBuf> {
    let path = root.join(MAP);
    path.is_file().then_some(path)
}

pub fn standard_file(root: &Path) -> Option<PathBuf> {
    let path = root.join(STANDARD);
    path.is_file().then_some(path)
}

pub fn root_prompt(root: &Path) -> String {
    let mut text = format!(
        "# Work folder\nYou are at the root of {}, a folder of projects, not a project itself. What lies here is projects.\n",
        root.display()
    );
    if let Some(map) = map_file(root) {
        text.push_str(&format!(
            "- The project map is `{}`: read it when you need to know what a project is.\n",
            map.display()
        ));
    }
    if let Some(standard) = standard_file(root) {
        text.push_str(&format!(
            "- The rules for projects here are `{}`: read it before making or changing a project.\n",
            standard.display()
        ));
    }
    text.push_str(
        "- A task about an existing project is done in that project: open it with `project` first.\n- A new task that leaves files gets a project of its own: `project` with `new`.\n- A plain question gets just an answer; make no project for it.\n",
    );
    text
}

pub fn project_hint(root: &Path) -> String {
    format!(
        "This is the work folder root ({}), a folder of projects, not a project: name a project in `path` (or open it with the `project` tool) instead of searching all of it.",
        root.display()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    fn config(text: &str) -> Config {
        toml::from_str(text).unwrap()
    }

    #[test]
    fn documents_is_the_default_only_when_it_exists() {
        let dir = crate::test_temp::TempDir::new("killi-work-default");
        let _home = crate::test_temp::Home::set(dir.path());
        let empty = config("");
        assert_eq!(root(&empty), None);
        std::fs::create_dir_all(dir.path().join("Documents")).unwrap();
        assert_eq!(root(&empty), Some(dir.path().join("Documents")));
    }

    #[test]
    fn an_empty_folder_switches_it_off_and_a_path_replaces_it() {
        let dir = crate::test_temp::TempDir::new("killi-work-set");
        let _home = crate::test_temp::Home::set(dir.path());
        std::fs::create_dir_all(dir.path().join("Documents")).unwrap();
        std::fs::create_dir_all(dir.path().join("work")).unwrap();
        assert_eq!(root(&config("[work]\nfolder = \"\"\n")), None);
        assert_eq!(
            root(&config(&format!(
                "[work]\nfolder = \"{}\"\n",
                dir.path().join("work").display()
            ))),
            Some(dir.path().join("work"))
        );
        assert_eq!(
            root(&config("[work]\nfolder = \"~/work\"\n")),
            Some(dir.path().join("work"))
        );
    }

    #[test]
    fn a_loose_start_moves_to_the_work_folder_and_a_chosen_one_stays() {
        let dir = crate::test_temp::TempDir::new("killi-work-start");
        let _home = crate::test_temp::Home::set(dir.path());
        let work = dir.path().join("Documents");
        std::fs::create_dir_all(&work).unwrap();
        let config = config("");
        assert_eq!(start_folder(dir.path(), &config), work);
        assert_eq!(start_folder(Path::new("/"), &config), work);
        let inside = crate::config::killi_home().join("sessions");
        assert_eq!(start_folder(&inside, &config), work);
        let chosen = dir.path().join("elsewhere");
        std::fs::create_dir_all(&chosen).unwrap();
        assert_eq!(start_folder(&chosen, &config), chosen);
    }

    #[test]
    fn the_root_is_known_and_described() {
        let dir = crate::test_temp::TempDir::new("killi-work-root");
        let _home = crate::test_temp::Home::set(dir.path());
        let work = dir.path().join("Documents");
        std::fs::create_dir_all(&work).unwrap();
        let config = config("");
        assert!(root_if(&work, &config).is_some());
        assert!(root_if(&work.join("app"), &config).is_none());
        std::fs::write(work.join(MAP), "# Projects\n").unwrap();
        let prompt = root_prompt(&work);
        assert!(prompt.contains("PROJECTS.md"), "{prompt}");
        assert!(!prompt.contains("STANDARD.md"), "{prompt}");
        assert!(project_hint(&work).contains("name a project"));
    }
}
