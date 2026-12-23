use super::*;

use std::io::{BufRead, BufReader};

const OPEN: &[u8] = br#"{"type":"open""#;
const EXIT: &[u8] = br#"{"type":"exit""#;

impl Session {
    pub fn mark_open(&mut self) {
        let _ = self.record(&serde_json::json!({"type": "open"}));
    }

    pub fn mark_exit(&mut self) {
        let _ = self.record(&serde_json::json!({"type": "exit"}));
    }
}

pub(super) fn cut_off(path: &Path) -> bool {
    let Ok(file) = File::open(path) else {
        return false;
    };
    let mut open = false;
    for line in BufReader::new(file).split(b'\n') {
        let Ok(line) = line else {
            return false;
        };
        if line.starts_with(OPEN) {
            open = true;
        } else if line.starts_with(EXIT) {
            open = false;
        }
    }
    open
}

pub fn named_in(dirs: &[&Path], arg: &Path) -> PathBuf {
    if arg.exists() || arg.components().count() != 1 {
        return arg.to_path_buf();
    }
    for dir in dirs {
        let by_id = project_dir(dir).join(arg).with_extension("jsonl");
        if by_id.is_file() {
            return by_id;
        }
    }
    arg.to_path_buf()
}

pub fn cut_off_latest_of(dirs: &[&Path]) -> Option<PathBuf> {
    let mut logs: Vec<(PathBuf, SystemTime)> = dirs.iter().flat_map(|dir| logs_in(dir)).collect();
    logs.sort_by_key(|(_, modified)| std::cmp::Reverse(*modified));
    logs.dedup_by(|a, b| a.0 == b.0);
    let (path, _) = logs
        .into_iter()
        .find(|(path, _)| !is_locked(path) && scan_prompts(path).is_some())?;
    cut_off(&path).then_some(path)
}

#[cfg(test)]
fn cut_off_latest_in(dir: &Path) -> Option<PathBuf> {
    cut_off_latest_of(&[dir])
}

fn logs_in(dir: &Path) -> Vec<(PathBuf, SystemTime)> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|e| e == "jsonl"))
        .filter_map(|path| {
            let modified = fs::metadata(&path).and_then(|m| m.modified()).ok()?;
            Some((path, modified))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn log(dir: &Path, name: &str, notes: &[&str], secs: u64) -> PathBuf {
        let path = dir.join(format!("{name}.jsonl"));
        let mut text = String::new();
        for entry in [
            json!({"type": "message", "message": {"role": "system", "content": "sys"}}),
            json!({"type": "message", "message": {"role": "user", "content": "fix it"}}),
        ] {
            text.push_str(&format!("{entry}\n"));
        }
        for note in notes {
            text.push_str(&format!("{{\"type\":\"{note}\",\"ts\":1}}\n"));
        }
        fs::write(&path, text).unwrap();
        let when = UNIX_EPOCH + Duration::from_secs(secs);
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(when)
            .unwrap();
        path
    }

    #[test]
    fn a_log_is_cut_off_when_its_last_note_is_open() {
        let dir = crate::test_temp::TempDir::new("killi-cut-off");
        assert!(cut_off(&log(&dir, "a", &["open"], 1)));
        assert!(cut_off(&log(&dir, "b", &["open", "signal"], 1)));
        assert!(cut_off(&log(&dir, "c", &["open", "exit", "open"], 1)));
        assert!(!cut_off(&log(&dir, "d", &["open", "exit"], 1)));

        assert!(!cut_off(&log(&dir, "e", &[], 1)));
        assert!(!cut_off(&log(&dir, "f", &["signal"], 1)));
    }

    #[test]
    fn resume_takes_a_session_id_as_well_as_a_path() {
        let dir = crate::test_temp::TempDir::new("killi-named");
        let _home = crate::test_temp::Home::set(&dir);
        let logs = project_dir(&dir);
        fs::create_dir_all(&logs).unwrap();
        let path = log(&logs, "1796000000-42", &[], 1);
        assert_eq!(named_in(&[&dir], Path::new("1796000000-42")), path);
        assert_eq!(named_in(&[&dir], &path), path);

        assert_eq!(named_in(&[&dir], Path::new("nope")), PathBuf::from("nope"));
        assert_eq!(named_in(&[&dir], Path::new("a/b")), PathBuf::from("a/b"));
    }

    #[test]
    fn the_notes_a_session_writes_are_read_back() {
        let dir = crate::test_temp::TempDir::new("killi-cut-off-written");
        let path = log(&dir, "a", &[], 1);
        let mut session = Session::open(&path).unwrap();
        session.mark_open();
        assert!(cut_off(&path));
        session.mark_exit();
        assert!(!cut_off(&path));
    }

    #[test]
    fn a_note_quoted_in_a_message_is_not_a_note() {
        let dir = crate::test_temp::TempDir::new("killi-cut-off-quoted");
        let path = log(&dir, "a", &["open"], 1);
        let quoted = json!({"type": "message", "message": {"role": "user", "content": "{\"type\":\"exit\"}\n{\"type\":\"exit\"}"}});
        let mut file = File::options().append(true).open(&path).unwrap();
        writeln!(file, "{quoted}").unwrap();
        assert!(cut_off(&path));
    }

    #[test]
    fn the_newest_session_is_continued_only_when_it_was_cut_off() {
        let dir = crate::test_temp::TempDir::new("killi-cut-off-latest");
        let older = log(&dir, "1", &["open"], 1_000);
        let newest = log(&dir, "2", &["open", "signal"], 2_000);
        assert_eq!(cut_off_latest_in(&dir), Some(newest.clone()));

        let held = Session::open(&newest).unwrap();
        assert_eq!(cut_off_latest_in(&dir), Some(older));
        drop(held);
        crate::test_temp::await_unlocked(&newest);

        fs::write(dir.join("3.jsonl"), "{\"type\":\"open\"}\n").unwrap();
        assert_eq!(cut_off_latest_in(&dir), Some(newest));

        log(&dir, "4", &["open", "exit"], 4_000_000_000);
        assert_eq!(cut_off_latest_in(&dir), None);
    }
}
