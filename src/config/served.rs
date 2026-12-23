use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{LazyLock, RwLock};
use std::time::Duration;

use serde_json::Value;

use super::*;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Served {
    pub context_window: Option<u64>,
    pub images: Option<bool>,
    pub efforts: Vec<String>,
    pub levels: Vec<Level>,
    pub default_reasoning_level: Option<String>,
    pub reply_tokens: Option<u64>,
    pub slots: Option<u32>,
    pub max_completion_tokens: Option<u64>,
}

static SERVED: LazyLock<RwLock<HashMap<String, HashMap<String, Served>>>> =
    LazyLock::new(|| RwLock::new(HashMap::new()));

pub(super) fn store(base_url: &str, map: HashMap<String, Served>) {
    if let Ok(mut served) = SERVED.write() {
        served.insert(base_url.trim_end_matches('/').to_string(), map);
    }
}

fn efforts(row: &Value) -> Vec<String> {
    row["supported_reasoning_efforts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|level| level.as_str().map(str::to_string))
        .collect()
}

fn cached(base_url: &str) -> bool {
    SERVED
        .read()
        .is_ok_and(|served| served.contains_key(base_url.trim_end_matches('/')))
}

pub fn lookup(base_url: &str, model: &str) -> Option<Served> {
    SERVED
        .read()
        .ok()?
        .get(base_url.trim_end_matches('/'))
        .and_then(|models| models.get(model))
        .cloned()
}

fn positive(value: &Value) -> Option<u64> {
    value.as_u64().filter(|n| *n > 0)
}

fn our_gateway(row: &Value) -> bool {
    row.get("default_reasoning_level").is_some()
        || row.get("reply_tokens").is_some()
        || row.get("slots").is_some()
        || row.get("reasoning_levels").is_some()
}

fn levels(row: &Value, efforts: &[String]) -> Vec<Level> {
    let ladder = local_ladder();
    if let Some(items) = row["reasoning_levels"].as_array() {
        return items
            .iter()
            .filter_map(|item| {
                let id = item["id"].as_str()?;
                Some(Level {
                    id: id.to_string(),
                    label: item["label"].as_str().unwrap_or_default().to_string(),
                    thinking_tokens: item["thinking_tokens"].as_u64(),
                })
            })
            .collect();
    }
    if our_gateway(row) && !efforts.is_empty() {
        return efforts
            .iter()
            .map(|id| {
                let normalized = super::levels::level_id(id);
                ladder
                    .iter()
                    .find(|level| level.id == normalized)
                    .cloned()
                    .unwrap_or_else(|| Level {
                        id: id.clone(),
                        label: String::new(),
                        thinking_tokens: None,
                    })
            })
            .collect();
    }
    efforts
        .iter()
        .map(|id| Level {
            id: id.clone(),
            label: String::new(),
            thinking_tokens: None,
        })
        .collect()
}

pub fn parse(body: &Value) -> HashMap<String, Served> {
    body["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let id = row["id"].as_str()?;
            let window = [
                &row["context_length"],
                &row["context_window"],
                &row["max_context_length"],
                &row["max_model_len"],
                &row["top_provider"]["context_length"],
                &row["meta"]["n_ctx"],
            ]
            .into_iter()
            .find_map(positive);
            let images = match row["architecture"]["input_modalities"].as_array() {
                Some(modalities) => Some(modalities.iter().any(|m| m.as_str() == Some("image"))),
                None => row["capabilities"].as_array().and_then(|caps| {
                    caps.iter()
                        .any(|c| matches!(c.as_str(), Some("vision" | "image_in")))
                        .then_some(true)
                }),
            };
            let efforts = efforts(row);
            Some((
                id.to_string(),
                Served {
                    context_window: window,
                    images,
                    levels: levels(row, &efforts),
                    default_reasoning_level: row["default_reasoning_level"]
                        .as_str()
                        .map(str::to_string),
                    reply_tokens: positive(&row["reply_tokens"]),
                    slots: row["slots"]
                        .as_u64()
                        .and_then(|n| u32::try_from(n).ok())
                        .filter(|n| *n > 0),
                    max_completion_tokens: positive(&row["max_completion_tokens"]),
                    efforts,
                },
            ))
        })
        .collect()
}

pub async fn fetch(
    base_url: &str,
    api_key: &str,
    headers: &BTreeMap<String, String>,
    ca_file: Option<&str>,
) {
    let root = base_url.trim_end_matches('/');
    let url = format!("{root}/models");
    let mut builder = reqwest::Client::builder()
        .user_agent(crate::llm::USER_AGENT)
        .connect_timeout(Duration::from_secs(2))
        .timeout(Duration::from_secs(4));
    if let Some(path) = ca_file
        && let Ok(pem) = std::fs::read(super::resolve::expand_home(path))
        && let Ok(cert) = reqwest::Certificate::from_pem(&pem)
    {
        builder = builder.add_root_certificate(cert);
    }
    let Ok(http) = builder.build() else {
        return;
    };
    let mut request = http
        .get(&url)
        .bearer_auth(api_key)
        .header(reqwest::header::ACCEPT, "application/json");
    for (name, value) in headers {
        request = request.header(name, value);
    }
    let Ok(response) = request.send().await else {
        return;
    };
    if !response.status().is_success() {
        return;
    }
    let Ok(bytes) = response.bytes().await else {
        return;
    };
    if let Ok(body) = serde_json::from_slice::<Value>(&bytes) {
        store(root, parse(&body));
    }
}

fn starting(config: &Config, alias: Option<&str>, defer_key: bool) -> Option<ResolvedModel> {
    match alias {
        Some(alias) => config
            .resolve(Some(alias))
            .or_else(|error| {
                if defer_key {
                    config.resolve_without_key(Some(alias))
                } else {
                    Err(error)
                }
            })
            .ok(),
        None if defer_key => config.resolve_without_key(None).ok(),
        None => config.resolve(None).ok(),
    }
}

fn missing(model: &Model) -> bool {
    model.max_context_size.is_none()
        || (model.capabilities.names.is_empty()
            && model.capabilities.patch == CapabilityPatch::default())
}

pub async fn prefetch(config: &Config, alias: Option<&str>, defer_key: bool) {
    super::catalog::spawn_refresh();
    let start = starting(config, alias, defer_key);
    if let Some(model) = &start
        && model.protocol == Protocol::OpenAi
        && model.plan.is_none()
        && let Some(entry) = config.models.get(&model.alias)
        && missing(entry)
        && let Some(provider) = config.providers.get(&entry.provider)
        && let Some(url) = entry
            .base_url
            .as_deref()
            .or(provider.base_url.as_deref())
            .map(|url| url.trim_end_matches('/'))
            .filter(|url| !cached(url))
        && let Some(key) = provider.ring(&entry.provider).current()
    {
        fetch(
            url,
            &key,
            &provider.custom_headers,
            provider.ca_file.as_deref(),
        )
        .await;
    }
    if let Some(model) = &start
        && model.protocol == Protocol::OpenAi
        && model.plan.is_none()
        && let Some(entry) = config.models.get(&model.alias)
        && let Some(provider) = config.providers.get(&entry.provider)
        && let Some(url) = entry
            .base_url
            .as_deref()
            .or(provider.base_url.as_deref())
            .map(|url| url.trim_end_matches('/').to_string())
            .filter(|url| !cached(url))
        && let Some(key) = provider.ring(&entry.provider).current()
    {
        let headers = provider.custom_headers.clone();
        let ca = provider.ca_file.as_deref().map(super::resolve::expand_home);
        tokio::spawn(async move {
            fetch(&url, &key, &headers, ca.as_deref()).await;
        });
    }
    let mut seen: HashSet<String> = start
        .as_ref()
        .map(|model| model.base_url.trim_end_matches('/').to_string())
        .into_iter()
        .collect();
    for (name, provider) in &config.providers {
        let Some(key) = provider.ring(name).current() else {
            continue;
        };
        let Some(url) = provider
            .base_url
            .as_deref()
            .map(|url| url.trim_end_matches('/'))
        else {
            continue;
        };
        if seen.contains(url) || cached(url) {
            continue;
        }
        let eligible = config.models.iter().any(|(alias, model)| {
            model.provider == name.as_str()
                && config.model_allowed(alias)
                && model.protocol.as_deref().unwrap_or(&provider.kind) == "openai"
        });
        if !eligible {
            continue;
        }
        seen.insert(url.to_string());
        let url = url.to_string();
        let headers = provider.custom_headers.clone();
        let ca_file = provider.ca_file.as_deref().map(super::resolve::expand_home);
        tokio::spawn(async move {
            fetch(&url, &key, &headers, ca_file.as_deref()).await;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn serve(
        body: &'static str,
        status: &'static str,
    ) -> (String, tokio::task::JoinHandle<String>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let asked = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buffer = vec![0u8; 4096];
            let read = socket.read(&mut buffer).await.unwrap();
            let request = String::from_utf8_lossy(&buffer[..read]).to_string();
            let answer = format!(
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = socket.write_all(answer.as_bytes()).await;
            request
        });
        (url, asked)
    }

    fn one(body: &str) -> Served {
        let value: Value = serde_json::from_str(body).unwrap();
        parse(&value).into_values().next().unwrap_or_default()
    }

    #[test]
    fn parses_the_gateway_row() {
        let served = one(concat!(
            r#"{"data":[{"id":"vision-model","object":"model","#,
            r#""context_length":204800,"max_completion_tokens":16384,"#,
            r#""architecture":{"input_modalities":["text","image"],"output_modalities":["text"]},"#,
            r#""supported_reasoning_efforts":["low","high","xhigh"]}]}"#
        ));
        assert_eq!(
            served,
            Served {
                context_window: Some(204800),
                images: Some(true),
                efforts: vec!["low".into(), "high".into(), "xhigh".into()],
                levels: vec![
                    Level {
                        id: "low".into(),
                        label: String::new(),
                        thinking_tokens: None
                    },
                    Level {
                        id: "high".into(),
                        label: String::new(),
                        thinking_tokens: None
                    },
                    Level {
                        id: "xhigh".into(),
                        label: String::new(),
                        thinking_tokens: None
                    },
                ],
                max_completion_tokens: Some(16384),
                ..Served::default()
            }
        );
    }

    #[test]
    fn parses_vllm_and_lm_studio_windows() {
        assert_eq!(
            one(r#"{"data":[{"id":"m","max_model_len":32768}]}"#).context_window,
            Some(32768)
        );
        assert_eq!(
            one(r#"{"data":[{"id":"m","max_context_length":4096}]}"#).context_window,
            Some(4096)
        );
    }

    #[test]
    fn parses_openrouter_and_llamacpp_windows() {
        assert_eq!(
            one(concat!(
                r#"{"data":[{"id":"m","top_provider":{"context_length":131072},"#,
                r#""architecture":{"input_modalities":["text"]}}]}"#
            )),
            Served {
                context_window: Some(131072),
                images: Some(false),
                ..Served::default()
            }
        );
        assert_eq!(
            one(r#"{"data":[{"id":"m","meta":{"n_ctx":8192,"n_ctx_train":32768}}]}"#)
                .context_window,
            Some(8192)
        );
    }

    #[test]
    fn capabilities_name_image_input_when_modalities_do_not() {
        for capability in ["vision", "image_in"] {
            let served = one(&format!(
                r#"{{"data":[{{"id":"m","capabilities":["tool_use","{capability}"]}}]}}"#
            ));
            assert_eq!(served.images, Some(true), "{capability}");
        }
    }

    #[test]
    fn a_row_with_nothing_says_nothing() {
        assert_eq!(one(r#"{"data":[{"id":"m"}]}"#), Served::default());
    }

    #[test]
    fn a_non_integer_or_zero_window_is_ignored() {
        assert_eq!(
            one(concat!(
                r#"{"data":[{"id":"m","context_length":0,"context_window":"4096","#,
                r#""max_context_length":-1,"meta":{"n_ctx":512.5},"max_model_len":2048}]}"#
            ))
            .context_window,
            Some(2048)
        );
    }

    #[test]
    fn a_model_without_config_metadata_uses_the_served_values() {
        let root = "http://served-test-window.invalid/v1";
        store(
            root,
            HashMap::from([(
                "m".to_string(),
                Served {
                    context_window: Some(204800),
                    images: Some(true),
                    ..Served::default()
                },
            )]),
        );
        let config: Config = toml::from_str(&format!(
            "[providers.served]\ntype = \"openai\"\nbase_url = \"{root}\"\napi_key = \"sk\"\n\n\
             [models.\"served/m\"]\nprovider = \"served\"\nmodel = \"m\"\n"
        ))
        .unwrap();
        let model = config.resolve(Some("served/m")).unwrap();
        assert_eq!(model.context_window, Some(204800));
        assert!(model.capabilities.image_in);
    }

    #[test]
    fn a_configured_window_wins_over_the_served_one() {
        let root = "http://served-test-config.invalid/v1";
        store(
            root,
            HashMap::from([(
                "m".to_string(),
                Served {
                    context_window: Some(204800),
                    images: Some(true),
                    ..Served::default()
                },
            )]),
        );
        let config: Config = toml::from_str(&format!(
            "[providers.served]\ntype = \"openai\"\nbase_url = \"{root}\"\napi_key = \"sk\"\n\n\
             [models.\"served/m\"]\nprovider = \"served\"\nmodel = \"m\"\n\
             max_context_size = 65536\n"
        ))
        .unwrap();
        let model = config.resolve(Some("served/m")).unwrap();
        assert_eq!(model.context_window, Some(65536));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_fetch_reads_the_endpoint_and_the_cache_finds_the_row() {
        let body = concat!(
            r#"{"data":[{"id":"m","context_length":204800,"#,
            r#""architecture":{"input_modalities":["text","image"]}}]}"#
        );
        let (url, asked) = serve(body, "200 OK").await;
        let base = format!("{url}/v1/");
        let headers = BTreeMap::from([("x-gateway".to_string(), "test".to_string())]);
        fetch(&base, "sk", &headers, None).await;
        let request = asked.await.unwrap();
        assert!(request.starts_with("GET /v1/models "), "{request}");
        assert!(
            request.to_lowercase().contains("authorization: bearer sk"),
            "{request}"
        );
        assert!(request.contains("x-gateway: test"), "{request}");
        assert_eq!(
            lookup(&base, "m"),
            Some(Served {
                context_window: Some(204800),
                images: Some(true),
                ..Served::default()
            })
        );
    }

    #[test]
    fn parses_the_gateway_levels_and_budgets() {
        let served = one(concat!(
            r#"{"data":[{"id":"local","context_length":204800,"reply_tokens":16384,"#,
            r#""slots":8,"max_completion_tokens":16384,"#,
            r#""default_reasoning_level":"max","#,
            r#""reasoning_levels":[{"id":"max","thinking_tokens":20000,"#,
            r#""label":"up to 20,000 tokens, hard problems"},{"id":"off","thinking_tokens":0,"label":""}],"#,
            r#""supported_reasoning_efforts":["max","off"]}]}"#
        ));
        assert_eq!(served.context_window, Some(204800));
        assert_eq!(served.reply_tokens, Some(16384));
        assert_eq!(served.slots, Some(8));
        assert_eq!(served.max_completion_tokens, Some(16384));
        assert_eq!(served.default_reasoning_level.as_deref(), Some("max"));
        assert_eq!(served.levels.len(), 2);
        assert_eq!(served.levels[0].thinking_tokens, Some(20_000));
        assert_eq!(served.levels[1].id, "off");
    }

    #[test]
    fn a_gateway_row_with_only_effort_ids_gets_the_local_ladder() {
        let served = one(concat!(
            r#"{"data":[{"id":"local","context_length":204800,"reply_tokens":16384,"#,
            r#""supported_reasoning_efforts":["max","xhigh","high","medium","low","minimal","off"]}]}"#
        ));
        assert_eq!(served.levels, local_ladder());
    }

    #[test]
    fn a_cloud_row_has_no_token_numbers_of_ours() {
        let served =
            one(r#"{"data":[{"id":"cloud","supported_reasoning_efforts":["low","high"]}]}"#);
        assert_eq!(served.efforts, vec!["low", "high"]);
        assert_eq!(served.levels[0].thinking_tokens, None);
        assert_eq!(served.levels[1].thinking_tokens, None);
    }
}
