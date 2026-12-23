use super::*;

pub async fn fetch_url(ctx: &Context, args: &Value) -> Output {
    fetch_url_with(ctx, args, max_download(), Manners::polite()).await
}

pub(super) async fn fetch_url_with(
    ctx: &Context,
    args: &Value,
    download_cap: usize,
    manners: Manners,
) -> Output {
    let Some(url) = args.get("url").and_then(Value::as_str) else {
        return Output::error("fetch_url needs `url`.");
    };
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Output::error("fetch_url only fetches http:// and https:// URLs.");
    }
    let url = raw_github(url);
    let flag = |key: &str| args.get(key).and_then(Value::as_bool).unwrap_or(false);
    let raw = flag("raw");
    if flag("screenshot") {
        return screenshot(ctx, &url).await;
    }
    if flag("render") {
        return match render(&url).await {
            Ok(dom) => page(ctx, dom, &url, raw).await,
            Err(e) => Output::error(e),
        };
    }
    if manners.cache
        && !raw
        && let Some(text) = page_cache::get(&url)
    {
        return shown(ctx, &text);
    }
    let client = match reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .timeout(Duration::from_secs(30))
        .build()
    {
        Ok(client) => client,
        Err(e) => return Output::error(format!("Could not create an HTTP client: {e}")),
    };
    match read(ctx, &client, &url, download_cap, manners, raw).await {
        Ok(text) => {
            if manners.cache && !raw {
                page_cache::put(&url, &text);
            }
            shown(ctx, &text)
        }
        Err(output) => output,
    }
}

async fn read(
    ctx: &Context,
    client: &reqwest::Client,
    url: &str,
    download_cap: usize,
    manners: Manners,
    raw: bool,
) -> Result<String, Output> {
    if !raw
        && let Some(door) = page_doors::door(url)
        && let Some(text) = door_text(client, &door, manners, download_cap).await
    {
        return Ok(text);
    }
    let response = get(client, url, manners, ACCEPT)
        .await
        .map_err(Output::error)?;
    let status = response.status();
    let challenged = response.headers().contains_key("cf-mitigated");
    let kind = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let final_url = response.url().to_string();
    let is_pdf = kind.contains("application/pdf")
        || url
            .split(['?', '#'])
            .next()
            .is_some_and(|u| u.to_ascii_lowercase().ends_with(".pdf"));

    if status.is_success() && !kind.is_empty() && !is_text(&kind) && !is_pdf {
        return Err(Output::error(format!(
            "{url} is `{kind}`, not text. PDFs aside, fetch_url only shows text, including HTML."
        )));
    }
    if status.is_success() && is_pdf {
        let bytes = match capped_body(response, download_cap).await {
            Ok(bytes) => bytes,
            Err(e) => {
                return Err(Output::error(format!(
                    "Could not read {url}: {}",
                    fetch_error(&e)
                )));
            }
        };
        let output = pdf_text(ctx, &bytes, url).await;
        return if output.is_error {
            Err(output)
        } else {
            Ok(output.text)
        };
    }
    let html = kind.contains("html");
    let text = if html {
        match page_read::read_html(response, download_cap).await {
            Ok(text) => text,
            Err(e) => {
                return Err(Output::error(format!(
                    "Could not read {url}: {}",
                    fetch_error(&e)
                )));
            }
        }
    } else {
        match capped_body(response, download_cap).await {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(e) => {
                return Err(Output::error(format!(
                    "Could not read {url}: {}",
                    fetch_error(&e)
                )));
            }
        }
    };
    if challenged || human_check(&text, status.as_u16()) {
        return Err(Output::error(format!(
            "{url} wants a human there (a bot check or captcha); use another source, or the site's own feed or API."
        )));
    }
    if !status.is_success() {
        let title = html_title(&text);
        let summary = match title {
            Some(title) => format!("{title} - {}", truncate(&plain(&text), 300)),
            None => truncate(&plain(&text), 400).to_string(),
        };
        let hint = if status.as_u16() == 404 {
            " The address is likely wrong; do not guess variants - find the real URL with web_search."
        } else {
            ""
        };
        return Err(Output::error(format!(
            "{url} answered HTTP {status}: {summary}{hint}"
        )));
    }
    if html || (kind.is_empty() && looks_like_html(text.as_bytes())) {
        if raw {
            return Ok(text);
        }
        let data = page_data::embedded(&text, &final_url);
        if let Some(article) = extract(text, final_url.clone())
            .await
            .filter(|a| a.len() >= MIN_READABLE)
        {
            return Ok(article);
        }
        if let Some(data) = data {
            return Ok(data);
        }
        return match render(&final_url).await {
            Ok(dom) => match extract(dom, final_url.clone()).await {
                Some(article) => Ok(article),
                None => Err(Output::error(format!(
                    "Could not find readable text in {url}."
                ))),
            },
            Err(_) => Err(Output::error(format!(
                "Could not find readable text in {url}. It may need JavaScript; try render."
            ))),
        };
    }
    if kind.is_empty() || is_text(&kind) {
        return Ok(text);
    }
    Err(Output::error(format!("{url} is `{kind}`, not text.")))
}

async fn door_text(
    client: &reqwest::Client,
    door: &page_doors::Door,
    manners: Manners,
    download_cap: usize,
) -> Option<String> {
    let accept = door.accept.unwrap_or("application/json");
    let response = get(client, &door.url, manners, accept).await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    let bytes = capped_body(response, download_cap).await.ok()?;
    let body = String::from_utf8_lossy(&bytes);
    (door.format)(&body)
}

async fn get(
    client: &reqwest::Client,
    url: &str,
    manners: Manners,
    accept: &str,
) -> Result<reqwest::Response, String> {
    let parsed = reqwest::Url::parse(url).map_err(|e| format!("Bad URL {url}: {e}"))?;
    if manners.robots
        && let Some(line) = page_robots::refusal(client, &parsed, manners).await
    {
        return Err(line);
    }
    let host = page_robots::authority(&parsed);
    let mut retried = false;
    loop {
        if manners.throttle {
            page_robots::wait_turn(&host).await;
        }
        let response = client
            .get(url)
            .header(reqwest::header::ACCEPT, accept)
            .send()
            .await
            .map_err(|e| format!("Could not fetch {url}: {}", fetch_error(&e)))?;
        if !retried && let Some(wait) = retry_after(&response) {
            tokio::time::sleep(wait).await;
            retried = true;
            continue;
        }
        return Ok(response);
    }
}

fn retry_after(response: &reqwest::Response) -> Option<Duration> {
    if !matches!(response.status().as_u16(), 429 | 503) {
        return None;
    }
    let value = response
        .headers()
        .get(reqwest::header::RETRY_AFTER)?
        .to_str()
        .ok()?;
    let secs: u64 = value.trim().parse().ok()?;
    if secs <= 10 {
        Some(Duration::from_secs(secs))
    } else {
        None
    }
}

fn human_check(text: &str, status: u16) -> bool {
    let mut end = text.len().min(200_000);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let head = text[..end].to_ascii_lowercase();
    const STRONG: [&str; 5] = [
        "just a moment...",
        "checking your browser",
        "cf-challenge",
        "cf_chl_opt",
        "attention required! | cloudflare",
    ];
    if STRONG.iter().any(|marker| head.contains(marker)) {
        return true;
    }
    (status == 403 || status == 503)
        && (head.contains("captcha") || head.contains("verify you are human"))
}

pub(super) fn fetch_error(error: &reqwest::Error) -> String {
    let detail = crate::llm::error_chain(error);
    let hint = if error.is_timeout() {
        " The site took too long; retry once or try another source."
    } else if detail.contains("dns error")
        || detail.contains("failed to lookup address")
        || detail.contains("Name or service not known")
        || detail.contains("nodename nor servname")
    {
        " The domain does not resolve - the host name is likely wrong or invented. Do not retry spelling variants; find the real domain with web_search."
    } else if error.is_connect() {
        " The site could not be reached (connection refused or network down); do not retry the same address repeatedly."
    } else if detail.contains("certificate") || detail.contains("tls") || detail.contains("SSL") {
        " The site's TLS certificate was rejected; report it instead of retrying."
    } else {
        ""
    };
    format!("{detail}.{hint}")
}

fn pdf_timeout() -> Duration {
    crate::limits::secs(crate::limits::get().web_pdf_timeout)
}

async fn pdf_text(ctx: &Context, bytes: &[u8], url: &str) -> Output {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let file =
        Temp(std::env::temp_dir().join(format!("killi-pdf-{}-{nanos}.pdf", std::process::id())));
    if let Err(e) = tokio::fs::write(&file.0, bytes).await {
        return Output::error(format!("Could not save the PDF from {url}: {e}"));
    }
    let child = match Command::new("pdftotext")
        .arg("-layout")
        .arg(&file.0)
        .arg("-")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .own_session()
        .kill_on_drop(true)
        .spawn()
    {
        Ok(child) => child,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Output::error(format!(
                "{url} is a PDF, and no `pdftotext` (poppler) is installed to read it; install it (e.g. `brew install poppler`) or use the HTML page instead."
            ));
        }
        Err(e) => return Output::error(format!("Could not run pdftotext on {url}: {e}")),
    };
    let _tracked = child.id().map(track);
    match tokio::time::timeout(pdf_timeout(), child.wait_with_output()).await {
        Ok(Ok(out)) if out.status.success() => {
            let text = String::from_utf8_lossy(&out.stdout).into_owned();
            if text.trim().is_empty() {
                Output::error(format!(
                    "{url} is a PDF with no extractable text (scanned images or encrypted); fetch_url cannot read it."
                ))
            } else {
                shown(ctx, text.trim())
            }
        }
        Ok(Ok(out)) => Output::error(format!(
            "{url} is a PDF pdftotext could not read: {}",
            truncate(&String::from_utf8_lossy(&out.stderr), 300)
        )),
        Ok(Err(e)) => Output::error(format!("Could not run pdftotext on {url}: {e}")),
        Err(_) => Output::error(format!(
            "{url} is a PDF pdftotext took more than {} s to read.",
            pdf_timeout().as_secs()
        )),
    }
}

fn is_text(kind: &str) -> bool {
    kind.contains("html")
        || kind.starts_with("text/")
        || kind.contains("json")
        || kind.contains("xml")
}

async fn capped_body(
    mut response: reqwest::Response,
    max_download: usize,
) -> reqwest::Result<Vec<u8>> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        let room = max_download.saturating_sub(body.len());
        body.extend_from_slice(&chunk[..chunk.len().min(room)]);
        if body.len() >= max_download {
            break;
        }
    }
    Ok(body)
}

pub(super) fn raw_github(url: &str) -> String {
    let Some(rest) = url.strip_prefix("https://github.com/") else {
        return url.to_string();
    };
    let parts: Vec<&str> = rest.splitn(5, '/').collect();
    match parts.as_slice() {
        [owner, repo, "blob", reference, path] => {
            format!("https://raw.githubusercontent.com/{owner}/{repo}/{reference}/{path}")
        }
        _ => url.to_string(),
    }
}

async fn page(ctx: &Context, dom: String, url: &str, raw: bool) -> Output {
    if raw {
        return shown(ctx, &dom);
    }
    match extract(dom, url.to_string()).await {
        Some(article) => shown(ctx, &article),
        None => Output::error(format!("Could not find readable text in {url}.")),
    }
}

pub(super) fn shown(ctx: &Context, text: &str) -> Output {
    shown_with(ctx, text, max_bytes())
}

pub(super) fn shown_with(ctx: &Context, text: &str, bytes_cap: usize) -> Output {
    let shown = truncate(text, bytes_cap);
    let more = text.len() - shown.len();
    if more == 0 {
        return Output::ok(text.to_string()).brief(format!("{} KB", text.len() / 1024));
    }
    let saved = match super::spill(ctx, "fetch", text) {
        Some(path) => format!(
            " The full text is saved at {}; read it with offset and limit.",
            path.display()
        ),
        None => String::new(),
    };
    Output::ok(format!(
        "{shown}\n\n[Showing the first {} of {} bytes.{saved}]",
        shown.len(),
        text.len()
    ))
    .brief(format!("{} KB", text.len() / 1024))
}

fn looks_like_html(bytes: &[u8]) -> bool {
    let start = String::from_utf8_lossy(&bytes[..bytes.len().min(512)]).to_ascii_lowercase();
    start.contains("<!doctype html") || start.contains("<html")
}
