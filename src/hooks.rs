use std::collections::BTreeMap;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

use crate::tools::bash::process::sh;
use crate::tools::{OwnSession, Tracked, track};

#[cfg(test)]
const OUTPUT_CAP: usize = 64 * 1024;

#[cfg(test)]
const MODEL_TEXT_BYTES: usize = 16 * 1024;

#[derive(Clone, Copy)]
struct HookCaps {
    output: usize,
    model_text: usize,
}

impl HookCaps {
    fn configured() -> Self {
        let limits = crate::limits::get();
        Self {
            output: crate::limits::size(limits.hook_output_bytes),
            model_text: crate::limits::size(limits.hook_model_text_bytes),
        }
    }

    #[cfg(test)]
    const UPSTREAM: Self = Self {
        output: OUTPUT_CAP,
        model_text: MODEL_TEXT_BYTES,
    };
}

const DRAIN_AFTER_EXIT: Duration = Duration::from_millis(200);

#[cfg(test)]
thread_local! {


    static NO_HOOKS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub fn disabled() -> bool {
    #[cfg(test)]
    if NO_HOOKS.with(|v| v.get()) {
        return true;
    }
    std::env::var_os("KILLI_NO_HOOKS").is_some()
}

#[derive(Debug, Default, Deserialize, Clone)]
#[serde(transparent)]
pub struct HooksConfig(BTreeMap<String, Vec<Hook>>);

#[derive(Debug, Deserialize, Clone)]
pub struct Hook {
    pub matcher: Option<String>,
    pub command: String,
    pub timeout: Option<u64>,
}

#[derive(Debug, Default)]
pub struct Outcome {
    pub block: Option<String>,

    pub halt: Option<String>,

    pub context: Vec<String>,

    pub failures: Vec<String>,
}

impl HooksConfig {
    pub fn add_settings(&mut self, text: &str) {
        let Ok(settings) = serde_json::from_str::<Value>(text) else {
            return;
        };
        let Some(events) = settings["hooks"].as_object() else {
            return;
        };
        for (event, groups) in events {
            for group in groups.as_array().into_iter().flatten() {
                let matcher = group["matcher"].as_str().map(str::to_string);
                for hook in group["hooks"].as_array().into_iter().flatten() {
                    let Some(command) = hook["command"].as_str().filter(|c| !c.trim().is_empty())
                    else {
                        continue;
                    };
                    if hook["type"].as_str().is_some_and(|t| t != "command") {
                        continue;
                    }
                    self.0.entry(event.clone()).or_default().push(Hook {
                        matcher: matcher.clone(),
                        command: command.to_string(),
                        timeout: hook["timeout"].as_u64(),
                    });
                }
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        disabled() || self.0.values().all(Vec::is_empty)
    }

    pub fn has_tool_hooks(&self) -> bool {
        !disabled()
            && ["PreToolUse", "PostToolUse"]
                .iter()
                .any(|event| self.0.get(*event).is_some_and(|hooks| !hooks.is_empty()))
    }

    pub async fn run(
        &self,
        event: &str,
        tool: Option<&str>,
        cwd: &Path,
        session: &str,
        payload: Value,
    ) -> Outcome {
        self.run_with(event, tool, cwd, session, payload, HookCaps::configured())
            .await
    }

    #[cfg(test)]
    pub(crate) async fn run_upstream(
        &self,
        event: &str,
        tool: Option<&str>,
        cwd: &Path,
        session: &str,
        payload: Value,
    ) -> Outcome {
        self.run_with(event, tool, cwd, session, payload, HookCaps::UPSTREAM)
            .await
    }

    async fn run_with(
        &self,
        event: &str,
        tool: Option<&str>,
        cwd: &Path,
        session: &str,
        mut payload: Value,
        caps: HookCaps,
    ) -> Outcome {
        let mut outcome = Outcome::default();
        if disabled() {
            return outcome;
        }
        let Some(hooks) = self.0.get(event) else {
            return outcome;
        };
        payload["hook_event_name"] = event.into();
        payload["session_id"] = session.into();
        payload["cwd"] = cwd.display().to_string().into();
        let input = payload.to_string();
        for hook in hooks {
            if !matches(hook.matcher.as_deref(), tool) {
                continue;
            }
            let timeout = Duration::from_secs(hook.timeout.unwrap_or(60));
            let Some((code, stdout, stderr)) =
                execute(&hook.command, cwd, &input, timeout, caps.output).await
            else {
                outcome.failures.push(hook.command.clone());
                continue;
            };
            if code == 2 {
                let reason = if stderr.trim().is_empty() {
                    format!("blocked by hook `{}`", hook.command)
                } else {
                    for_model_with(stderr.trim(), caps.model_text)
                };
                outcome.block.get_or_insert(reason);
                continue;
            }
            if code != 0 {
                continue;
            }
            match serde_json::from_str::<Value>(stdout.trim()) {
                Ok(answer) if answer.is_object() => {
                    let specific = &answer["hookSpecificOutput"];
                    let halt = answer["continue"] == false;
                    if halt {
                        let reason = answer["stopReason"]
                            .as_str()
                            .or(answer["reason"].as_str())
                            .unwrap_or("no reason given");
                        outcome
                            .halt
                            .get_or_insert(for_model_with(reason, caps.model_text));
                    }

                    let stop_event = matches!(event, "Stop" | "SubagentStop");
                    if answer["decision"] == "block"
                        || specific["permissionDecision"] == "deny"
                        || (halt && !stop_event)
                    {
                        let reason = answer["reason"]
                            .as_str()
                            .or(specific["permissionDecisionReason"].as_str())
                            .or(answer["stopReason"].as_str())
                            .unwrap_or("blocked by a hook");
                        outcome
                            .block
                            .get_or_insert(for_model_with(reason, caps.model_text));
                    }
                    if let Some(context) = specific["additionalContext"]
                        .as_str()
                        .filter(|c| !c.is_empty())
                    {
                        outcome
                            .context
                            .push(for_model_with(context, caps.model_text));
                    }
                }
                _ if !stdout.trim().is_empty()
                    && matches!(event, "UserPromptSubmit" | "SessionStart") =>
                {
                    outcome
                        .context
                        .push(for_model_with(stdout.trim(), caps.model_text));
                }
                _ => {}
            }
        }
        outcome
    }
}

fn for_model_with(text: &str, cap: usize) -> String {
    let kept = crate::llm::truncate(text, cap);
    if kept.len() == text.len() {
        return text.to_string();
    }
    format!(
        "{kept}\n[hook output cut at {} of {} bytes]",
        kept.len(),
        text.len()
    )
}

fn matches(matcher: Option<&str>, tool: Option<&str>) -> bool {
    let (Some(matcher), Some(tool)) = (matcher.filter(|m| !m.is_empty() && *m != "*"), tool) else {
        return true;
    };
    regex::RegexBuilder::new(&format!("^(?:{matcher})$"))
        .case_insensitive(true)
        .build()
        .is_ok_and(|re| re.is_match(tool))
}

struct Group {
    pgid: Option<u32>,
    _tracked: Option<Tracked>,
}

impl Group {
    fn new(id: Option<u32>) -> Self {
        Self {
            pgid: id,
            _tracked: id.map(track),
        }
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        if let Some(pgid) = self.pgid {
            // SAFETY: killpg only signals the process group this hook was started in.
            unsafe { libc::killpg(pgid as libc::pid_t, libc::SIGKILL) };
        }
    }
}

fn spawn_hook(command: &str, cwd: &Path) -> std::io::Result<tokio::process::Child> {
    let command = expand_home(command);
    let mut child = Command::new(sh());
    child
        .arg("-c")
        .arg(&command)
        .current_dir(cwd)
        .env("CLAUDE_PROJECT_DIR", cwd)
        .env("KILLI_PROJECT_DIR", cwd)
        .env("KILLI_HOME", crate::config::killi_home())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .own_session()
        .kill_on_drop(true);
    if let Some(tmp) = crate::tools::tmp_folder::prepare(cwd) {
        child.env("TMPDIR", tmp);
    }
    child.spawn()
}

fn expand_home(command: &str) -> String {
    match command.strip_prefix("~/") {
        Some(rest) => format!("\"$HOME\"/{rest}"),
        None => command.to_string(),
    }
}

async fn execute(
    command: &str,
    cwd: &Path,
    input: &str,
    timeout: Duration,
    cap: usize,
) -> Option<(i32, String, String)> {
    let mut child = spawn_hook(command, cwd).ok()?;
    let mut group = Group::new(child.id());
    let mut stdin = child.stdin.take();
    let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let status = {
        let io = async {
            let feed = async {
                if let Some(stdin) = stdin.as_mut() {
                    let _ = stdin.write_all(input.as_bytes()).await;
                }
                drop(stdin);
            };
            tokio::join!(
                feed,
                drain(stdout, &mut out, cap),
                drain(stderr, &mut err, cap)
            )
        };
        let wait = child.wait();
        tokio::pin!(io, wait);
        tokio::time::timeout(timeout, async {
            tokio::select! {
                status = &mut wait => {
                    let _ = tokio::time::timeout(DRAIN_AFTER_EXIT, &mut io).await;
                    status
                }
                _ = &mut io => wait.await,
            }
        })
        .await
    };
    let status = status.ok()?.ok()?;
    group.pgid = None;
    group._tracked = None;
    Some((
        status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out).into_owned(),
        String::from_utf8_lossy(&err).into_owned(),
    ))
}

async fn drain(pipe: Option<impl AsyncRead + Unpin>, kept: &mut Vec<u8>, cap: usize) {
    let Some(mut pipe) = pipe else {
        return;
    };
    let mut buf = [0; 8192];
    while let Ok(read @ 1..) = pipe.read(&mut buf).await {
        let room = cap.saturating_sub(kept.len());
        kept.extend_from_slice(&buf[..read.min(room)]);
    }
}

pub fn tool_payload(name: &str, input: &Value, response: Option<&str>) -> Value {
    let mut payload = json!({"tool_name": name, "tool_input": input});
    if let Some(response) = response {
        payload["tool_response"] = response.into();
    }
    payload
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod expand_tests {
    use super::*;

    #[test]
    fn a_home_command_keeps_spaces_together() {
        assert_eq!(expand_home("~/bin/my hook.sh"), "\"$HOME\"/bin/my hook.sh");
        assert_eq!(expand_home("echo ~/x"), "echo ~/x");
        assert_eq!(expand_home("~/"), "\"$HOME\"/");
    }
}
