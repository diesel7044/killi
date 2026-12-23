use std::ffi::{CStr, CString, c_char};
use std::process::ExitCode;

use tokio::io::AsyncReadExt;

use super::browser::{Running, browser_timeout};
use super::*;

const RENDER_PAGE: &str = "--render-page";
const PNG: &str = "--png";
const TIMEOUT: &str = "--timeout";
const PAGE_CAP: Duration = Duration::from_secs(40);

unsafe extern "C" {
    fn KilWebPage(
        url: *const c_char,
        agent: *const c_char,
        png: *const c_char,
        timeout: f64,
        error: *mut c_char,
        error_len: usize,
    ) -> i32;
}

fn page_timeout() -> Duration {
    browser_timeout().min(PAGE_CAP)
}

fn page_command(url: &str, png: Option<&std::path::Path>) -> Result<Command, String> {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("Only http and https pages are rendered.".into());
    }
    let program =
        std::env::current_exe().map_err(|e| format!("Could not find the killi program: {e}"))?;
    let mut command = Command::new(program);
    command
        .arg(RENDER_PAGE)
        .arg(url)
        .arg(TIMEOUT)
        .arg(page_timeout().as_secs().to_string());
    if let Some(png) = png {
        command.arg(PNG).arg(png);
    }
    command
        .stdin(Stdio::null())
        .own_session()
        .kill_on_drop(true);
    Ok(command)
}

async fn read_capped(
    child: &mut Running,
    cap: usize,
    wait: Duration,
) -> Result<(Vec<u8>, Vec<u8>), ()> {
    let mut stdout = child.child.stdout.take().expect("piped stdout");
    let mut stderr = child.child.stderr.take().expect("piped stderr");
    let read = async {
        let mut out = Vec::new();
        let mut chunk = [0u8; 64 * 1024];
        let mut full = false;
        loop {
            match stdout.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let room = cap.saturating_sub(out.len());
                    out.extend_from_slice(&chunk[..n.min(room)]);
                    if out.len() >= cap {
                        full = true;
                        break;
                    }
                }
            }
        }
        let mut said = Vec::new();
        if !full {
            let _ = stderr.read_to_end(&mut said).await;
        }
        (out, said)
    };
    tokio::time::timeout(wait, read).await.map_err(|_| ())
}

pub(super) async fn render(url: &str) -> Result<String, String> {
    let mut command = page_command(url, None)?;
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = Running::start(&mut command, None)?;
    let (out, said) = read_capped(&mut child, max_download(), browser_timeout())
        .await
        .map_err(|()| {
            format!(
                "WebKit took more than {} s on {url}.",
                browser_timeout().as_secs()
            )
        })?;
    drop(child);
    let dom = String::from_utf8_lossy(&out).into_owned();
    if !dom.trim().is_empty() {
        return Ok(dom);
    }
    let said = truncate(&String::from_utf8_lossy(&said), 300)
        .trim()
        .to_string();
    Err(if said.is_empty() {
        format!("WebKit returned nothing for {url}.")
    } else {
        format!("WebKit returned nothing for {url}: {said}")
    })
}

pub(super) async fn capture(url: &str, file: &std::path::Path) -> Result<(), String> {
    let mut command = page_command(url, Some(file))?;
    command.stdout(Stdio::null()).stderr(Stdio::piped());
    let mut child = Running::start(&mut command, None)?;
    let mut stderr = child.child.stderr.take().expect("piped stderr");
    let said = tokio::spawn(async move {
        let mut said = Vec::new();
        let _ = stderr.read_to_end(&mut said).await;
        said
    });
    let waited = tokio::time::timeout(browser_timeout(), child.child.wait()).await;
    drop(child);
    let said = said.await.unwrap_or_default();
    match waited {
        Err(_) => Err(format!(
            "WebKit took more than {} s on {url}.",
            browser_timeout().as_secs()
        )),
        Ok(Ok(status)) if status.success() && file.metadata().is_ok_and(|m| m.len() > 0) => Ok(()),
        _ => {
            let said = truncate(&String::from_utf8_lossy(&said), 300)
                .trim()
                .to_string();
            Err(if said.is_empty() {
                format!("WebKit made no screenshot of {url}.")
            } else {
                format!("WebKit made no screenshot of {url}: {said}")
            })
        }
    }
}

fn usage() -> ExitCode {
    eprintln!(
        "killi: --render-page takes one URL, with optional --timeout <seconds> and --png <file>"
    );
    ExitCode::FAILURE
}

fn render_hidden(url: &str, png: Option<&str>, timeout: f64) -> ExitCode {
    let (Ok(url), Ok(agent)) = (
        CString::new(url),
        CString::new(concat!("killi/", env!("CARGO_PKG_VERSION"))),
    ) else {
        return usage();
    };
    let png = match png.map(CString::new) {
        None => None,
        Some(Ok(png)) => Some(png),
        Some(Err(_)) => return usage(),
    };
    let mut error = [0 as c_char; 1024];
    let result = unsafe {
        KilWebPage(
            url.as_ptr(),
            agent.as_ptr(),
            png.as_ref().map_or(std::ptr::null(), |png| png.as_ptr()),
            timeout,
            error.as_mut_ptr(),
            error.len(),
        )
    };
    if result == 0 {
        return ExitCode::SUCCESS;
    }
    let message = unsafe { CStr::from_ptr(error.as_ptr()) }.to_string_lossy();
    eprintln!("killi: {message}");
    ExitCode::FAILURE
}

pub(crate) fn render_page(args: &[String]) -> Option<ExitCode> {
    if args.first().map(String::as_str) != Some(RENDER_PAGE) {
        return None;
    }
    let mut url = None;
    let mut png = None;
    let mut timeout = PAGE_CAP.as_secs_f64();
    let mut rest = args[1..].iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            TIMEOUT => timeout = rest.next().and_then(|s| s.parse().ok()).unwrap_or(timeout),
            PNG => png = rest.next().cloned(),
            other if url.is_none() && !other.starts_with('-') => url = Some(other),
            _ => return Some(usage()),
        }
    }
    Some(match url {
        Some(url) => render_hidden(url, png.as_deref(), timeout),
        None => usage(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shell(script: &str) -> Running {
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", script])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .kill_on_drop(true);
        Running::start(&mut command, None).unwrap()
    }

    #[test]
    fn only_web_pages_are_rendered() {
        assert!(page_command("file:///etc/passwd", None).is_err());
        let command = page_command("https://example.test/", None).unwrap();
        let args: Vec<String> = command
            .as_std()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args[0], RENDER_PAGE);
        assert_eq!(args[1], "https://example.test/");
        assert_eq!(args[2], TIMEOUT);
    }

    #[test]
    fn only_the_hidden_mode_starts_a_page() {
        assert!(render_page(&["-p".into(), "hi".into()]).is_none());
        assert_eq!(render_page(&[RENDER_PAGE.into()]), Some(ExitCode::FAILURE));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_child_that_prints_past_the_cap_is_cut_off() {
        let mut child = shell("yes x");
        let (out, _) = read_capped(&mut child, 4096, Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(out.len(), 4096);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_child_that_never_ends_is_stopped_by_the_wait() {
        let mut child = shell("sleep 30");
        assert!(
            read_capped(&mut child, 4096, Duration::from_millis(100))
                .await
                .is_err()
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn the_child_says_why_it_failed() {
        let mut child = shell("echo broken >&2; exit 1");
        let (out, said) = read_capped(&mut child, 4096, Duration::from_secs(5))
            .await
            .unwrap();
        assert!(out.is_empty());
        assert_eq!(String::from_utf8_lossy(&said).trim(), "broken");
    }
}
