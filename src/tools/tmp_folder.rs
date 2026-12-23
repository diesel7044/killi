use std::path::{Path, PathBuf};

const MAX_TMP_PATH: usize = 70;

pub(crate) const ICLOUD_MARK: &str = "com.apple.fileprovider.ignore#P";

pub(crate) fn is_project(dir: &Path) -> bool {
    dir.join(".git").exists() || dir.join("AGENTS.md").is_file()
}

pub(crate) fn path(cwd: &Path) -> Option<PathBuf> {
    if is_project(cwd) {
        Some(cwd.join("tmp"))
    } else {
        None
    }
}

pub(crate) fn prepare(cwd: &Path) -> Option<PathBuf> {
    let tmp = path(cwd)?;
    std::fs::create_dir_all(&tmp).ok()?;
    let _ = mark(&tmp);
    exclude(cwd);
    pick(&tmp)
}

fn pick(tmp: &Path) -> Option<PathBuf> {
    if tmp.as_os_str().len() <= MAX_TMP_PATH {
        Some(tmp.to_path_buf())
    } else {
        None
    }
}

fn exclude(cwd: &Path) {
    let git = cwd.join(".git");
    let info = if git.is_dir() {
        git.join("info")
    } else if let Ok(text) = std::fs::read_to_string(&git) {
        let Some(dir) = text.trim().strip_prefix("gitdir: ") else {
            return;
        };
        let dir = Path::new(dir);
        let dir = if dir.is_absolute() {
            dir.to_path_buf()
        } else {
            cwd.join(dir)
        };
        dir.join("info")
    } else {
        return;
    };
    let file = info.join("exclude");
    let mut text = std::fs::read_to_string(&file).unwrap_or_default();
    if text.lines().any(|line| line.trim() == "/tmp/") {
        return;
    }
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str("/tmp/\n");
    if std::fs::create_dir_all(&info).is_ok() {
        let _ = std::fs::write(&file, text);
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn mark(dir: &Path) -> std::io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let path = CString::new(dir.as_os_str().as_bytes())
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "path has a NUL"))?;
    let name = CString::new(ICLOUD_MARK).expect("the mark has no NUL");
    // SAFETY: path and name are valid C strings, and the value is empty.
    let code = unsafe { libc::setxattr(path.as_ptr(), name.as_ptr(), std::ptr::null(), 0, 0, 0) };
    if code == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn mark(_dir: &Path) -> std::io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_temp::TempDir;

    #[test]
    fn a_folder_that_is_no_project_gets_no_tmp() {
        let plain = TempDir::new("killi-tmp-plain");
        assert!(!is_project(&plain));
        assert_eq!(prepare(&plain), None);
        assert!(!plain.join("tmp").exists());
    }

    #[test]
    fn a_project_gets_its_tmp_made() {
        let project = TempDir::new("killi-tmp-project");
        std::fs::create_dir(project.join(".git")).unwrap();
        let tmp = project.join("tmp");
        prepare(&project);
        assert!(tmp.is_dir());
        assert_eq!(path(&project), Some(tmp));
    }

    #[test]
    fn an_agents_file_makes_a_project_too() {
        let project = TempDir::new("killi-tmp-agents");
        std::fs::write(project.join("AGENTS.md"), "rules").unwrap();
        assert!(is_project(&project));
    }

    #[test]
    fn a_short_path_is_used_as_it_is() {
        assert_eq!(pick(Path::new("/p/tmp")), Some(PathBuf::from("/p/tmp")));
    }

    #[test]
    fn a_path_too_long_for_a_socket_gets_no_tmp_dir() {
        let long = PathBuf::from(format!("/{}", "x".repeat(MAX_TMP_PATH)));
        assert_eq!(pick(&long), None);
    }

    #[test]
    fn tmp_is_excluded_from_git() {
        let project = TempDir::new("killi-tmp-exclude");
        std::fs::create_dir_all(project.join(".git/info")).unwrap();
        exclude(&project);
        exclude(&project);
        let text = std::fs::read_to_string(project.join(".git/info/exclude")).unwrap();
        assert_eq!(text.matches("/tmp/").count(), 1, "{text}");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_tmp_folder_is_marked_for_icloud() {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let dir = TempDir::new("killi-tmp-mark");
        let tmp = dir.join("tmp");
        std::fs::create_dir(&tmp).unwrap();
        mark(&tmp).unwrap();
        let name = CString::new(ICLOUD_MARK).unwrap();
        let path = CString::new(tmp.as_os_str().as_bytes()).unwrap();
        // SAFETY: both pointers come from live CStrings.
        let size =
            unsafe { libc::getxattr(path.as_ptr(), name.as_ptr(), std::ptr::null_mut(), 0, 0, 0) };
        assert_eq!(size, 0);
    }
}
