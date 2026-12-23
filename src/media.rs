use std::collections::HashSet;
use std::future::Future;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

use crate::config::Config;
use crate::image::{self, Settings};
use crate::tools::{Context as ToolContext, Output, image_type, image_url_async};

const CALL_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const POLL: Duration = Duration::from_secs(2);
const PROBE_TIMEOUT: Duration = Duration::from_secs(4);
const DEFAULT_SIZE: &str = "1024x1024";
const DEFAULT_SECONDS: u64 = 30;
const LM_MODEL: &str = "acestep-5Hz-lm-4B-Q8_0.gguf";
const SYNTH_MODEL: &str = "acestep-v15-xl-sft-Q8_0.gguf";

#[derive(Clone, Debug)]
struct Endpoint {
    base_url: String,
    api_key: Option<String>,
    model: Option<String>,
    gateway: bool,
}

impl Endpoint {
    fn root(&self) -> &str {
        self.base_url.trim_end_matches('/')
    }
}

fn http(timeout: Duration) -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .user_agent(crate::llm::USER_AGENT)
        .connect_timeout(Duration::from_secs(15))
        .timeout(timeout)
        .build()?)
}

fn auth(request: reqwest::RequestBuilder, key: Option<&str>) -> reqwest::RequestBuilder {
    match key.filter(|key| !key.is_empty()) {
        Some(key) => request.bearer_auth(key),
        None => request,
    }
}

fn one_line(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    crate::llm::truncate(&text, 300).to_string()
}

async fn response_text(response: reqwest::Response, url: &str) -> Result<String> {
    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    if !status.is_success() {
        bail!("{url} answered {status}: {}", image::error_gist(&text));
    }
    Ok(text)
}

async fn response_json(response: reqwest::Response, url: &str) -> Result<Value> {
    image::reply_json(&response_text(response, url).await?)
}

fn not_served(error: &anyhow::Error) -> bool {
    let text = format!("{error:#}");
    ["404", "405", "501", "not found", "is not installed"]
        .iter()
        .any(|s| text.contains(s))
}

async fn endpoints(config: &Config) -> Vec<Endpoint> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let image = config.image.settings();
    if image.configured() {
        let endpoint = Endpoint {
            base_url: image.base_url.clone(),
            api_key: image.api_key.clone(),
            model: (!image.model.is_empty()).then_some(image.model.clone()),
            gateway: false,
        };
        seen.insert(endpoint.root().to_string());
        out.push(endpoint);
    }
    for provider in config.providers.values() {
        let Some(base_url) = provider
            .base_url
            .as_deref()
            .filter(|url| !url.trim().is_empty())
        else {
            continue;
        };
        let root = base_url.trim_end_matches('/').to_string();
        if !seen.insert(root.clone()) {
            continue;
        }
        out.push(Endpoint {
            base_url: root,
            api_key: provider.key_list().into_iter().next(),
            model: None,
            gateway: false,
        });
    }
    for model in config.models.values() {
        let Some(base_url) = model
            .base_url
            .as_deref()
            .filter(|url| !url.trim().is_empty())
        else {
            continue;
        };
        let root = base_url.trim_end_matches('/').to_string();
        if seen.insert(root.clone()) {
            out.push(Endpoint {
                base_url: root,
                api_key: config
                    .providers
                    .get(&model.provider)
                    .and_then(|p| p.key_list().into_iter().next()),
                model: None,
                gateway: false,
            });
        }
    }
    if let Ok(client) = http(PROBE_TIMEOUT) {
        let checks = out
            .iter()
            .map(|endpoint| async { is_gateway(&client, endpoint).await });
        let flags = futures_util::future::join_all(checks).await;
        for (endpoint, gateway) in out.iter_mut().zip(flags) {
            endpoint.gateway = gateway;
        }
    }
    out.sort_by_key(|endpoint| !endpoint.gateway);
    out
}

async fn is_gateway(client: &reqwest::Client, endpoint: &Endpoint) -> bool {
    let url = format!("{}/models", endpoint.root());
    let Ok(response) = auth(client.get(&url), endpoint.api_key.as_deref())
        .send()
        .await
    else {
        return false;
    };
    let Ok(text) = response.text().await else {
        return false;
    };
    let Ok(value) = image::reply_json(&text) else {
        return false;
    };
    value["data"].as_array().into_iter().flatten().any(|row| {
        row.get("reasoning_levels").is_some()
            || row.get("default_reasoning_level").is_some()
            || row.get("reply_tokens").is_some()
            || row.get("slots").is_some()
    })
}

async fn first_serving<F, Fut, T>(list: &[Endpoint], call: F) -> Result<(T, Endpoint)>
where
    F: Fn(&Endpoint) -> Fut,
    Fut: Future<Output = Result<T>>,
{
    let mut last = None;
    for endpoint in list {
        match call(endpoint).await {
            Ok(value) => return Ok((value, endpoint.clone())),
            Err(error) if not_served(&error) => last = Some(error),
            Err(error) => return Err(error),
        }
    }
    Err(last.unwrap_or_else(|| anyhow::anyhow!("no media provider is configured")))
}

async fn call_image(
    http: &reqwest::Client,
    endpoint: &Endpoint,
    prompt: &str,
    size: &str,
) -> Result<Vec<u8>> {
    let url = format!("{}/images/generations", endpoint.root());
    let mut body = json!({
        "prompt": prompt,
        "n": 1,
        "size": size,
        "response_format": "b64_json"
    });
    if let Some(model) = endpoint.model.as_deref().filter(|m| !m.is_empty()) {
        body["model"] = json!(model);
    }
    let response = auth(
        http.post(&url)
            .header("content-type", "application/json")
            .body(body.to_string()),
        endpoint.api_key.as_deref(),
    )
    .send()
    .await
    .with_context(|| format!("could not reach {url}"))?;
    let reply = response_json(response, &url).await?;
    match image::payload(&reply)? {
        image::Payload::Bytes(bytes) => Ok(bytes),
        image::Payload::Url(picture_url) => {
            let mut response = auth(http.get(&picture_url), endpoint.api_key.as_deref())
                .send()
                .await
                .and_then(|r| r.error_for_status())
                .map_err(anyhow::Error::from)
                .with_context(|| format!("could not download the picture from {picture_url}"))?;
            let max = crate::limits::size(crate::limits::get().image_download_bytes);
            let mut bytes = Vec::new();
            while let Some(chunk) = response.chunk().await? {
                bytes.extend_from_slice(&chunk);
                if bytes.len() > max {
                    bail!(
                        "the picture at {picture_url} is over {} MB",
                        max / 1024 / 1024
                    );
                }
            }
            Ok(bytes)
        }
    }
}

pub async fn image_with(
    settings: &Settings,
    prompt: &str,
    dir: &Path,
    file: Option<&str>,
) -> Result<PathBuf> {
    let path = image::generate_named(settings, prompt, dir, file).await?;
    reveal(&path);
    Ok(path)
}

pub async fn image_tool(ctx: &ToolContext, args: &Value) -> Output {
    let Some(prompt) = args
        .get("prompt")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    else {
        return Output::error("generate_image needs `prompt`.");
    };
    let size = args
        .get("size")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_SIZE);
    let count = crate::tools::uint(args, "count").unwrap_or(1).clamp(1, 8) as usize;
    let file = args.get("file").and_then(Value::as_str);
    let started = Instant::now();
    let cwd = ctx.cwd();
    let result = generate_images(prompt, size, count, file, &cwd).await;
    let seconds = started.elapsed().as_secs();
    match result {
        Ok(saved) => {
            let mut output = if saved.len() == 1 {
                let (path, bytes) = &saved[0];
                Output::ok(format!(
                    "Saved {} ({} KB, {seconds}s).",
                    path.display(),
                    bytes / 1024
                ))
                .brief(format!("{} KB, {seconds}s", saved[0].1 / 1024))
            } else {
                let names = saved
                    .iter()
                    .map(|(path, bytes)| format!("{} ({} KB)", path.display(), bytes / 1024))
                    .collect::<Vec<_>>()
                    .join(", ");
                let total: u64 = saved.iter().map(|(_, bytes)| *bytes).sum();
                Output::ok(format!("Saved {count} pictures: {names} ({seconds}s)."))
                    .brief(format!("{count} pictures, {} KB, {seconds}s", total / 1024))
            };
            if ctx.images.get()
                && let Some((path, _)) = saved.first()
                && let Some(media) = image_type(path)
                && let Ok((url, _)) =
                    image_url_async(&path.display().to_string(), path, media).await
            {
                output.image = Some(url);
            }
            output
        }
        Err(error) => Output::error(one_line(&format!("{error:#}"))),
    }
}

async fn generate_images(
    prompt: &str,
    size: &str,
    count: usize,
    file: Option<&str>,
    dir: &Path,
) -> Result<Vec<(PathBuf, u64)>> {
    let config = Config::load().ok();
    let list = match &config {
        Some(config) => endpoints(config).await,
        None => Vec::new(),
    };
    let http = http(CALL_TIMEOUT)?;
    let stem = file.and_then(image::file_stem);
    let (first, endpoint) = first_serving(&list, |endpoint| {
        let client = http.clone();
        let endpoint = endpoint.clone();
        async move { call_image(&client, &endpoint, prompt, size).await }
    })
    .await?;
    let path = save_picture(dir, stem.as_deref(), prompt, &first)?;
    reveal(&path);
    let mut saved = vec![(path, first.len() as u64)];
    for _ in 1..count {
        let bytes = call_image(&http, &endpoint, prompt, size).await?;
        let path = save_picture(dir, stem.as_deref(), prompt, &bytes)?;
        reveal(&path);
        saved.push((path, bytes.len() as u64));
    }
    Ok(saved)
}

fn save_picture(dir: &Path, stem: Option<&str>, prompt: &str, bytes: &[u8]) -> Result<PathBuf> {
    let name = stem
        .map(str::to_string)
        .unwrap_or_else(|| image::name_from_prompt(prompt, "image"));
    image::save_named(dir, &name, image::extension(bytes), bytes)
}

pub async fn music_tool(ctx: &ToolContext, args: &Value) -> Output {
    let Some(prompt) = args
        .get("prompt")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    else {
        return Output::error("generate_music needs `prompt`.");
    };
    let lyrics = args
        .get("lyrics")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let seconds = crate::tools::uint(args, "seconds")
        .unwrap_or(DEFAULT_SECONDS)
        .clamp(10, 600);
    let file = args.get("file").and_then(Value::as_str);
    let started = Instant::now();
    let cwd = ctx.cwd();
    match generate_music(prompt, lyrics, seconds, file, &cwd).await {
        Ok((path, bytes)) => {
            let elapsed = started.elapsed().as_secs();
            reveal(&path);
            Output::ok(format!(
                "Saved {} ({} KB, {seconds}s of music, made in {elapsed}s).",
                path.display(),
                bytes / 1024
            ))
            .brief(format!("{} KB, {elapsed}s", bytes / 1024))
        }
        Err(error) => Output::error(one_line(&format!("{error:#}"))),
    }
}

pub async fn music_with(prompt: &str, dir: &Path) -> Result<PathBuf> {
    let (path, _) = generate_music(prompt, None, DEFAULT_SECONDS, None, dir).await?;
    reveal(&path);
    Ok(path)
}

async fn generate_music(
    prompt: &str,
    lyrics: Option<&str>,
    seconds: u64,
    file: Option<&str>,
    dir: &Path,
) -> Result<(PathBuf, usize)> {
    let config = Config::load().ok();
    let list = match &config {
        Some(config) => endpoints(config).await,
        None => Vec::new(),
    };
    let http = http(CALL_TIMEOUT)?;
    let (bytes, _) = first_serving(&list, |endpoint| {
        let client = http.clone();
        let endpoint = endpoint.clone();
        async move { call_music(&client, &endpoint, prompt, lyrics, seconds).await }
    })
    .await?;
    let ext = if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WAVE") {
        "wav"
    } else if bytes.starts_with(b"ID3") || bytes.starts_with(&[0xff, 0xfb]) {
        "mp3"
    } else {
        "wav"
    };
    let name = file
        .and_then(image::file_stem)
        .unwrap_or_else(|| image::name_from_prompt(prompt, "music"));
    let path = image::save_named(dir, &name, ext, &bytes)?;
    Ok((path, bytes.len()))
}

async fn call_music(
    http: &reqwest::Client,
    endpoint: &Endpoint,
    prompt: &str,
    lyrics: Option<&str>,
    seconds: u64,
) -> Result<Vec<u8>> {
    let base = endpoint.root();
    let lm_url = format!("{base}/music/lm");
    let lm_body = json!({
        "caption": prompt,
        "lyrics": lyrics.unwrap_or("[Instrumental]"),
        "duration": seconds,
        "lm_mode": "generate",
        "use_cot_caption": true,
        "lm_model": LM_MODEL
    });
    let reply = post_job(http, &lm_url, endpoint.api_key.as_deref(), &lm_body).await?;
    let lm_id = reply["id"]
        .as_str()
        .context("the music service returned no job id")?
        .to_string();
    wait_job(http, base, endpoint.api_key.as_deref(), &lm_id).await?;
    let result_url = format!("{base}/music/job?id={lm_id}&result=1");
    let response = auth(http.get(&result_url), endpoint.api_key.as_deref())
        .send()
        .await
        .with_context(|| format!("could not reach {result_url}"))?;
    let text = response_text(response, &result_url).await?;
    let items: Value = image::reply_json(&text)?;
    let first = items
        .as_array()
        .and_then(|items| items.first())
        .context("the music language model returned no audio codes")?
        .clone();

    let mut synth = first.clone();
    synth["synth_model"] = json!(SYNTH_MODEL);
    synth["inference_steps"] = json!(50);
    synth["guidance_scale"] = json!(7.0);
    synth["shift"] = json!(1.0);
    synth["output_format"] = json!("wav16");
    let synth_url = format!("{base}/music/synth");
    let reply = post_job(http, &synth_url, endpoint.api_key.as_deref(), &synth).await?;
    let synth_id = reply["id"]
        .as_str()
        .context("the music service returned no synth job id")?
        .to_string();
    wait_job(http, base, endpoint.api_key.as_deref(), &synth_id).await?;
    let result_url = format!("{base}/music/job?id={synth_id}&result=1");
    let response = auth(http.get(&result_url), endpoint.api_key.as_deref())
        .send()
        .await
        .with_context(|| format!("could not reach {result_url}"))?;
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let body = response.bytes().await?;
    if content_type.contains("multipart") {
        let boundary = content_type
            .split("boundary=")
            .nth(1)
            .map(|rest| {
                rest.trim()
                    .trim_matches('"')
                    .split(';')
                    .next()
                    .unwrap_or_default()
            })
            .unwrap_or_default();
        audio_part(&body, boundary).context("the music service returned no audio part")
    } else {
        let value = image::reply_json(&String::from_utf8_lossy(&body))?;
        let b64 = value["audio"]
            .as_str()
            .or_else(|| value["b64_json"].as_str())
            .context("the music service returned no audio")?;
        use base64::Engine;
        Ok(base64::engine::general_purpose::STANDARD
            .decode(b64)
            .context("the music service returned unreadable audio")?)
    }
}

async fn post_job(
    http: &reqwest::Client,
    url: &str,
    key: Option<&str>,
    body: &Value,
) -> Result<Value> {
    let response = auth(
        http.post(url)
            .header("content-type", "application/json")
            .body(body.to_string()),
        key,
    )
    .send()
    .await
    .with_context(|| format!("could not reach {url}"))?;
    response_json(response, url).await
}

async fn wait_job(http: &reqwest::Client, base: &str, key: Option<&str>, id: &str) -> Result<()> {
    let url = format!("{base}/music/job?id={id}");
    loop {
        let response = auth(http.get(&url), key)
            .send()
            .await
            .with_context(|| format!("could not reach {url}"))?;
        let value = response_json(response, &url).await?;
        match value["status"].as_str() {
            Some("done") | Some("completed") | Some("succeeded") => return Ok(()),
            Some("failed") | Some("cancelled") | Some("error") => {
                bail!("music job failed: {}", one_line(&value.to_string()))
            }
            _ => tokio::time::sleep(POLL).await,
        }
    }
}

fn audio_part(body: &[u8], boundary: &str) -> Option<Vec<u8>> {
    if boundary.is_empty() {
        return None;
    }
    let sep = format!("--{boundary}");
    let sep = sep.as_bytes();
    let mut at = 0;
    while let Some(rel) = body[at..].windows(sep.len()).position(|w| w == sep) {
        let start = at + rel + sep.len();
        let rest = &body[start..];
        let Some(end) = rest.windows(sep.len()).position(|w| w == sep) else {
            break;
        };
        let chunk = &rest[..end];
        let chunk = chunk.strip_prefix(b"\r\n").unwrap_or(chunk);
        if let Some(split) = chunk.windows(4).position(|w| w == b"\r\n\r\n") {
            let headers = String::from_utf8_lossy(&chunk[..split]).to_ascii_lowercase();
            if headers.contains("content-type: audio/") {
                let data = &chunk[split + 4..];
                let data = data.strip_suffix(b"\r\n").unwrap_or(data);
                return Some(data.to_vec());
            }
        }
        at = start + end;
    }
    None
}

fn reveal(path: &Path) {
    if !cfg!(target_os = "macos")
        || !std::io::stdout().is_terminal()
        || std::env::args()
            .skip(1)
            .any(|arg| arg == "-p" || arg == "--prompt")
    {
        return;
    }
    let _ = std::process::Command::new("open")
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_multipart_result_gives_its_first_audio_part() {
        let body = b"--B\r\ncontent-type: text/plain\r\n\r\ninfo\r\n--B\r\ncontent-type: audio/wav\r\n\r\nRIFFxxxxWAVE\r\n--B--\r\n";
        assert_eq!(audio_part(body, "B").unwrap(), b"RIFFxxxxWAVE");
        assert!(audio_part(body, "").is_none());
    }

    #[test]
    fn errors_are_one_clear_line() {
        assert_eq!(one_line("bad\nmodel\nname"), "bad model name");
        assert!(not_served(&anyhow::anyhow!(
            "https://x answered 404 Not Found"
        )));
        assert!(!not_served(&anyhow::anyhow!(
            "https://x answered 400 bad prompt"
        )));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn generate_music_runs_both_steps_with_keep_alive_spaces() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let mut seen = Vec::new();
            for _ in 0..6 {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                let mut buf = [0u8; 4096];
                loop {
                    let n = socket.read(&mut buf).await.unwrap();
                    if n == 0 {
                        break;
                    }
                    request.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&request);
                    if text.contains("\r\n\r\n")
                        && (text.starts_with("POST") || text.starts_with("GET"))
                    {
                        break;
                    }
                }
                let text = String::from_utf8_lossy(&request).into_owned();
                seen.push(text.clone());
                let (body, ctype) = if text.starts_with("POST /v1/music/lm") {
                    ("   \n{\"id\":\"lm-1\"}".to_string(), "application/json")
                } else if text.contains("/music/job?id=lm-1&result=1") {
                    (
                        "[{\"audio_codes\":[1,2,3]}]".to_string(),
                        "application/json",
                    )
                } else if text.starts_with("POST /v1/music/synth") {
                    ("{\"id\":\"synth-1\"}".to_string(), "application/json")
                } else if text.contains("/music/job?id=synth-1&result=1") {
                    (
                        "--B\r\ncontent-type: audio/wav\r\n\r\nRIFFxxxxWAVE\r\n--B--\r\n"
                            .to_string(),
                        "multipart/mixed; boundary=B",
                    )
                } else {
                    ("{\"status\":\"done\"}".to_string(), "application/json")
                };
                let ctype = format!("content-type: {ctype}\r\n");
                let reply = format!(
                    "HTTP/1.1 200 OK\r\n{ctype}content-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                socket.write_all(reply.as_bytes()).await.unwrap();
            }
            assert!(
                seen.iter()
                    .any(|r| r.contains("\"lm_model\":\"acestep-5Hz-lm-4B-Q8_0.gguf\""))
            );
            assert!(
                seen.iter()
                    .any(|r| r.contains("\"synth_model\":\"acestep-v15-xl-sft-Q8_0.gguf\""))
            );
        });
        let endpoint = Endpoint {
            base_url: format!("http://127.0.0.1:{port}/v1"),
            api_key: Some("k".into()),
            model: None,
            gateway: true,
        };
        let http = http(Duration::from_secs(20)).unwrap();
        let bytes = call_music(&http, &endpoint, "a short song", None, 30)
            .await
            .unwrap();
        assert_eq!(bytes, b"RIFFxxxxWAVE");
    }
}
