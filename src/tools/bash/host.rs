use std::cell::RefCell;
use std::collections::HashMap;
use std::process::Stdio;
use std::rc::Rc;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Label {
    pub host: String,
    pub os: String,
}

impl std::fmt::Display for Label {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "[{} | {}]", self.host, self.os)
    }
}

#[derive(Default)]
pub struct Hosts {
    known: HashMap<String, String>,
}

impl Hosts {
    pub fn label(&self, host: &str) -> Option<Label> {
        self.known.get(host).map(|os| Label {
            host: host.into(),
            os: os.clone(),
        })
    }

    pub fn remember(&mut self, host: &str, os: &str) {
        self.known.insert(host.to_string(), os.to_string());
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub host: String,
    pub remote: String,
    pub prefix: Vec<String>,
    pub options: Vec<String>,
}

pub fn local_label() -> Label {
    let mut buf = [0 as libc::c_char; 256];
    // SAFETY: gethostname writes at most `buf.len()` bytes, including a NUL terminator.
    let host = if unsafe { libc::gethostname(buf.as_mut_ptr(), buf.len()) } == 0 {
        // SAFETY: gethostname NUL-terminated the buffer on success.
        unsafe { std::ffi::CStr::from_ptr(buf.as_ptr()) }
            .to_string_lossy()
            .into_owned()
    } else {
        "?".into()
    };
    let host = host.split('.').next().unwrap_or("?").to_string();
    let os = match std::env::consts::OS {
        "macos" => "macOS",
        "linux" => "Linux",
        _ => "?",
    };
    Label {
        host,
        os: os.to_string(),
    }
}

pub fn ssh_target(command: &str) -> Option<Target> {
    let words = words(command)?;
    let ssh_at = match words.first().map(String::as_str) {
        Some("ssh") => 0,
        Some("sshpass") => words.iter().position(|word| word == "ssh")?,
        _ => return None,
    };
    let prefix = words[..ssh_at].to_vec();
    let args = &words[ssh_at + 1..];
    const ARG_OPTS: &[&str] = &[
        "-B", "-b", "-c", "-D", "-E", "-F", "-I", "-i", "-J", "-L", "-l", "-m", "-O", "-o", "-p",
        "-Q", "-R", "-S", "-W", "-w",
    ];
    let mut options = Vec::new();
    let mut at = 0;
    while at < args.len() {
        let word = &args[at];
        if word.starts_with('-') && word.len() > 1 {
            options.push(word.clone());
            let takes_next = !word.contains('=') && ARG_OPTS.contains(&word.as_str());
            at += 1;
            if takes_next && let Some(value) = args.get(at) {
                options.push(value.clone());
                at += 1;
            }
        } else {
            break;
        }
    }
    let remote = args.get(at)?;
    if remote.starts_with('-')
        || !remote
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-._:@[]".contains(c))
    {
        return None;
    }
    let host = remote
        .rsplit_once('@')
        .map_or(remote.as_str(), |(_, host)| host);
    if host.is_empty() {
        return None;
    }
    if words[ssh_at + 1 + at + 1..]
        .iter()
        .any(|word| word == "ssh" || word == "sshpass" || word.contains("ssh "))
    {
        return None;
    }
    Some(Target {
        host: host.to_string(),
        remote: remote.clone(),
        prefix,
        options,
    })
}

#[cfg(test)]
pub fn label(hosts: &Hosts, target: Option<&Target>) -> Label {
    match target {
        Some(target) => hosts.label(&target.host).unwrap_or_else(|| Label {
            host: target.host.clone(),
            os: "?".into(),
        }),
        None => local_label(),
    }
}

pub async fn probe(hosts: Rc<RefCell<Hosts>>, target: Option<Target>) -> Label {
    let Some(target) = target else {
        return local_label();
    };
    if let Some(known) = hosts.borrow().label(&target.host) {
        return known;
    }
    let os = tokio::time::timeout(Duration::from_secs(10), run_uname(&target))
        .await
        .ok()
        .flatten()
        .unwrap_or_else(|| "?".into());
    hosts.borrow_mut().remember(&target.host, &os);
    Label {
        host: target.host,
        os,
    }
}

async fn run_uname(target: &Target) -> Option<String> {
    let mut cmd = match target.prefix.first() {
        Some(first) => {
            let mut cmd = tokio::process::Command::new(first);
            cmd.args(&target.prefix[1..]);
            cmd.arg("ssh");
            cmd
        }
        None => tokio::process::Command::new("ssh"),
    };
    cmd.args(&target.options)
        .args([
            "-o",
            "BatchMode=yes",
            "-o",
            "ConnectTimeout=10",
            &target.remote,
            "uname",
            "-s",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let output = cmd.output().await.ok()?;
    if !output.status.success() {
        return None;
    }
    match String::from_utf8_lossy(&output.stdout).trim() {
        "Darwin" => Some("macOS".into()),
        "Linux" => Some("Linux".into()),
        _ => None,
    }
}

fn words(command: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut started = false;
    let mut quote = None;
    let mut chars = command.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Some('\'') => {
                if c == '\'' {
                    quote = None;
                } else {
                    current.push(c);
                }
            }
            Some('"') => match c {
                '"' => quote = None,
                '\\' => current.push(chars.next()?),
                _ => current.push(c),
            },
            Some(_) => unreachable!(),
            None => match c {
                '\'' | '"' => {
                    started = true;
                    quote = Some(c);
                }
                '\\' => {
                    started = true;
                    current.push(chars.next()?);
                }
                c if c.is_whitespace() => {
                    if started {
                        out.push(std::mem::take(&mut current));
                        started = false;
                    }
                }
                ';' | '|' | '&' | '<' | '>' | '(' | ')' | '{' | '}' | '`' | '#' => return None,
                '$' if matches!(chars.peek(), Some('(') | Some('{')) => return None,
                _ => {
                    started = true;
                    current.push(c);
                }
            },
        }
    }
    if quote.is_some() {
        return None;
    }
    if started {
        out.push(current);
    }
    (!out.is_empty()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_single_plain_ssh_command_names_a_remote_host() {
        let cases = [
            ("ssh oracle uname -a", Some("oracle")),
            (
                "ssh -i ~/.ssh/id_ed25519 user@oracle 'uptime'",
                Some("oracle"),
            ),
            (
                "sshpass -e ssh -o StrictHostKeyChecking=no root@10.0.0.2 hostname",
                Some("10.0.0.2"),
            ),
            ("scp a oracle:/tmp", None),
            ("rsync -a . oracle:/tmp", None),
            ("ssh oracle uptime && ssh other uptime", None),
            ("ssh oracle uptime; echo done", None),
            ("ssh oracle 'ssh other uptime'", None),
            ("echo hi | ssh oracle cat", None),
            ("ssh -i key user@oracle uptime | grep load", None),
        ];
        for (command, host) in cases {
            assert_eq!(
                ssh_target(command).map(|t| t.host),
                host.map(str::to_string),
                "{command}"
            );
        }
    }

    #[test]
    fn ssh_options_are_copied_into_the_probe() {
        let target = ssh_target("ssh -i key -o BatchMode=no user@box.example 'uptime'").unwrap();
        assert_eq!(target.host, "box.example");
        assert_eq!(target.remote, "user@box.example");
        assert_eq!(target.options, ["-i", "key", "-o", "BatchMode=no"]);
    }

    #[test]
    fn the_local_label_has_a_short_host_name_and_system() {
        let label = local_label();
        assert!(!label.host.is_empty());
        assert!(!label.host.contains('.'));
        assert!(label.os == "macOS" || label.os == "Linux", "{}", label.os);
    }

    #[test]
    fn a_host_is_remembered_once() {
        let mut hosts = Hosts::default();
        assert_eq!(label(&hosts, None), local_label());
        hosts.remember("oracle", "Linux");
        let target = ssh_target("ssh oracle uptime").unwrap();
        assert_eq!(
            label(&hosts, Some(&target)),
            Label {
                host: "oracle".into(),
                os: "Linux".into()
            }
        );
    }
}
