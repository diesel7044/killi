use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use super::home;

pub(super) fn killi_home() -> PathBuf {
    #[cfg(test)]
    {
        let place = resolve();
        crate::test_temp::refuse_real_folder(&place);
        place
    }
    #[cfg(not(test))]
    {
        static PLACE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
        PLACE.get_or_init(resolve).clone()
    }
}

pub(crate) fn env_set() -> bool {
    std::env::var_os("KILLI_HOME").is_some_and(|value| !value.is_empty())
}

pub(crate) fn display(path: &Path) -> String {
    display_in(path, &home())
}

fn display_in(path: &Path, home: &Path) -> String {
    match path.strip_prefix(home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".to_string(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

fn resolve() -> PathBuf {
    resolve_in(
        &home(),
        std::env::var_os("KILLI_HOME").as_deref(),
        std::env::var_os("XDG_CONFIG_HOME").as_deref(),
        cfg!(target_os = "macos"),
    )
}

fn resolve_in(home: &Path, asked: Option<&OsStr>, xdg: Option<&OsStr>, macos: bool) -> PathBuf {
    if let Some(folder) = asked_folder(asked, home) {
        return folder;
    }
    let old = home.join(".killi");
    if old.exists() {
        return old;
    }
    standard_in(home, xdg, macos)
}

fn asked_folder(value: Option<&OsStr>, home: &Path) -> Option<PathBuf> {
    let value = value.filter(|value| !value.is_empty())?;
    let path = PathBuf::from(value);
    if let Ok(rest) = path.strip_prefix("~") {
        return Some(home.join(rest));
    }
    path.is_absolute().then_some(path)
}

fn standard_in(home: &Path, xdg: Option<&OsStr>, macos: bool) -> PathBuf {
    if macos {
        return home.join("Library/Application Support/killi");
    }
    xdg.map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| home.join(".config"))
        .join("killi")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_temp::TempDir;

    fn mac(home: &Path) -> PathBuf {
        home.join("Library/Application Support/killi")
    }

    #[test]
    fn an_asked_folder_wins_over_an_old_one() {
        let dir = TempDir::new("killi-place-asked");
        std::fs::create_dir_all(dir.join(".killi")).unwrap();
        let asked = Path::new("/some/where else");
        assert_eq!(
            resolve_in(dir.path(), Some(asked.as_os_str()), None, true),
            asked.to_path_buf()
        );
        assert_eq!(
            resolve_in(dir.path(), Some(OsStr::new("~/profile")), None, true),
            dir.join("profile")
        );
    }

    #[test]
    fn an_empty_ask_is_ignored() {
        let dir = TempDir::new("killi-place-empty");
        std::fs::create_dir_all(dir.join(".killi")).unwrap();
        assert_eq!(
            resolve_in(dir.path(), Some(OsStr::new("")), None, true),
            dir.join(".killi")
        );
    }

    #[test]
    fn an_old_folder_goes_on_and_wins_over_the_standard_one() {
        let dir = TempDir::new("killi-place-old");
        std::fs::create_dir_all(dir.join(".killi")).unwrap();
        std::fs::create_dir_all(mac(dir.path())).unwrap();
        assert_eq!(resolve_in(dir.path(), None, None, true), dir.join(".killi"));
    }

    #[test]
    fn the_standard_folder_is_used_when_it_exists_or_at_first_start() {
        let dir = TempDir::new("killi-place-standard");
        assert_eq!(resolve_in(dir.path(), None, None, true), mac(dir.path()));
        assert!(!mac(dir.path()).exists());
        std::fs::create_dir_all(mac(dir.path())).unwrap();
        assert_eq!(resolve_in(dir.path(), None, None, true), mac(dir.path()));
    }

    #[test]
    fn linux_uses_xdg_config_home_or_dot_config() {
        let dir = TempDir::new("killi-place-linux");
        let xdg = dir.join("xdg");
        assert_eq!(
            resolve_in(dir.path(), None, Some(xdg.as_os_str()), false),
            xdg.join("killi")
        );
        assert_eq!(
            resolve_in(dir.path(), None, Some(OsStr::new("relative")), false),
            dir.join(".config/killi")
        );
        assert_eq!(
            resolve_in(dir.path(), None, None, false),
            dir.join(".config/killi")
        );
    }

    #[test]
    fn shown_paths_shorten_the_home_prefix() {
        let home = Path::new("/Users/a b");
        let full = home.join("Library/Application Support/killi/config.toml");
        assert_eq!(
            display_in(&full, home),
            "~/Library/Application Support/killi/config.toml"
        );
        assert_eq!(display_in(home, home), "~");
        assert_eq!(display_in(Path::new("/elsewhere/x"), home), "/elsewhere/x");
    }
}
