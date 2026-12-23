use super::*;

mod child;
mod crew;
mod group;
mod swarm;

pub(super) struct GlobalSlot {
    _file: std::fs::File,
}

impl GlobalSlot {
    fn slots_dir() -> std::path::PathBuf {
        crate::config::killi_home().join("run").join("agent-slots")
    }

    fn try_acquire_in(dir: &std::path::Path, cap: usize) -> std::io::Result<Option<Self>> {
        std::fs::create_dir_all(dir)?;
        for i in 0..cap {
            let path = dir.join(format!("slot-{i}.lock"));
            let file = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(&path)?;
            match file.try_lock() {
                Ok(()) => return Ok(Some(Self { _file: file })),
                Err(std::fs::TryLockError::WouldBlock) => continue,
                Err(std::fs::TryLockError::Error(e)) => return Err(e),
            }
        }
        Ok(None)
    }

    pub(super) async fn acquire(cap: usize) -> std::io::Result<Option<Self>> {
        if cap == 0 {
            return Ok(None);
        }
        let dir = Self::slots_dir();
        loop {
            if let Some(slot) = Self::try_acquire_in(&dir, cap)? {
                return Ok(Some(slot));
            }
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
    }
}

pub(super) use crew::{Child, ChildDone, Crew, Job, Unfinished, add_stats, tag};
pub(super) use swarm::swarm_work;

use background::{BgStart, BgWork, Partial, Route, moved_note};
use dispatch::neutralize_in_place;

fn not_run_note(hit: usize, kind: ErrorKind) -> String {
    let limit = match kind {
        ErrorKind::Quota => "has spent its quota",
        _ => "is rate-limiting requests",
    };
    format!(
        "Not run: the provider {limit} (subagent #{} failed on it), so the rest of this group was not run into the same limit. Run the remaining work again once it clears.",
        hit + 1
    )
}

pub(super) const CHILD_REMINDER: &str = "<system-reminder>You are a worker on one self-contained task, one level below the main session, and cannot start other workers. Do not call agent or agent_swarm, even if earlier instructions ask you to delegate. Do the assigned work yourself, without waiting on anything in the background, and report any blockers to your parent.</system-reminder>";

pub(super) const CHILD_PLAN_ON: &str = "<system-reminder>Plan mode is on. Research and plan only: write and edit are blocked, and bash runs only read-only commands. When your plan is ready, write it in your final message instead of calling exit_plan_mode.</system-reminder>";

fn child_prompt(prompt: &str) -> String {
    format!("{}\n\n{CHILD_REMINDER}", subagent_prompt(prompt))
}

pub(crate) fn subagent_prompt(prompt: &str) -> String {
    format!(
        "{prompt}\n\nReport in at most 300 words. Write the details, long outputs and exact \
         file:line findings to a file under the project's tmp/ or the session folder and give \
         its path in your report. End your final message with one line: `Status: ready` when \
         the work is done, `blocked` (say what you need), `failed` (say what failed), or \
         `waiting` (say what you wait on)."
    )
}

fn log_name(agent: &Agent) -> String {
    agent
        .session
        .log_path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

pub(super) fn reserve_swarm(used: usize, requested: usize) -> Result<(), String> {
    let max = crate::swarm::max_items();
    let remaining = max.saturating_sub(used);
    if requested > remaining {
        return Err(format!(
            "This turn's swarm budget has {remaining} subagents left, but this call needs {requested}. Use fewer items or finish with the existing reports; the total limit is {max}."
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn child_task_overrides_inherited_delegation_instructions() {
        let prompt = child_prompt("Do the task.");
        assert!(prompt.starts_with("Do the task."));
        assert!(prompt.contains("Status: ready"));
        assert!(prompt.contains("at most 300 words"));
        assert!(prompt.contains("give its path"));
        assert!(prompt.ends_with(CHILD_REMINDER));
        assert!(CHILD_REMINDER.contains("cannot start other workers"));
        assert!(
            CHILD_REMINDER.starts_with("<system-reminder>")
                && CHILD_REMINDER.ends_with("</system-reminder>")
        );
        assert!(!subagent_prompt("Do the task.").contains(CHILD_REMINDER));
    }

    #[test]
    fn global_slot_is_exclusive_across_processes() {
        let dir = std::env::temp_dir().join(format!(
            "killi-slot-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let slot_path = dir.join("slot-0.lock");
        let ready = dir.join("ready");

        let mut child = std::process::Command::new("python3")
            .args([
                "-c",
                "import fcntl,sys,time,pathlib\np=sys.argv[1]; r=sys.argv[2]\nf=open(p,'a+')\nfcntl.flock(f.fileno(),fcntl.LOCK_EX)\npathlib.Path(r).write_text('1')\ntime.sleep(30)\n",
                slot_path.to_str().unwrap(),
                ready.to_str().unwrap(),
            ])
            .spawn()
            .unwrap();
        for _ in 0..100 {
            if ready.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(ready.exists(), "helper did not lock");

        let got = GlobalSlot::try_acquire_in(&dir, 1).unwrap();
        assert!(
            got.is_none(),
            "slot should be busy while another process holds it"
        );

        let _ = child.kill();
        let _ = child.wait();

        let got = GlobalSlot::try_acquire_in(&dir, 1).unwrap();
        assert!(got.is_some(), "slot should be free after process exit");
        drop(got);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn global_max_subagents_default_is_off() {
        let settings = crate::agent::Settings::default();
        assert_eq!(settings.global_max_subagents, 0);
    }
}
