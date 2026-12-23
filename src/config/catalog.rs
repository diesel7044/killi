use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use serde_json::Value;

use super::cache_path;

const CATALOG_URL: &str = "https://models.dev/api.json";
const FILE: &str = "context-windows.json";
const MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

static LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

fn normalize(id: &str) -> String {
    id.rsplit_once('/')
        .map_or(id, |(_, last)| last)
        .to_ascii_lowercase()
}

pub(super) fn windows(catalog: &Value) -> HashMap<String, u64> {
    let mut votes: HashMap<String, HashMap<u64, usize>> = HashMap::new();
    for provider in catalog.as_object().into_iter().flatten() {
        for (id, entry) in provider.1["models"].as_object().into_iter().flatten() {
            let Some(window) = entry["limit"]["context"].as_u64().filter(|n| *n > 0) else {
                continue;
            };
            *votes
                .entry(normalize(id))
                .or_default()
                .entry(window)
                .or_default() += 1;
        }
    }
    votes
        .into_iter()
        .filter_map(|(id, counts)| {
            counts
                .into_iter()
                .max_by_key(|(window, votes)| (*votes, *window))
                .map(|(window, _)| (id, window))
        })
        .collect()
}

fn read(path: &Path) -> HashMap<String, u64> {
    fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<HashMap<String, u64>>(&text).ok())
        .unwrap_or_default()
}

pub(super) fn lookup(model: &str) -> Option<u64> {
    let _guard = LOCK.lock().expect("catalog cache lock poisoned");
    read(&cache_path(FILE)).get(&normalize(model)).copied()
}

fn stale(path: &Path) -> bool {
    fs::metadata(path)
        .and_then(|meta| meta.modified())
        .map_or(true, |modified| {
            modified.elapsed().map_or(true, |age| age > MAX_AGE)
        })
}

pub(super) fn spawn_refresh() {
    let path = cache_path(FILE);
    if cfg!(test) || !stale(&path) {
        return;
    }
    tokio::spawn(async move {
        refresh(path).await;
    });
}

async fn refresh(path: PathBuf) {
    let Ok(http) = reqwest::Client::builder()
        .user_agent(crate::llm::USER_AGENT)
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(30))
        .build()
    else {
        return;
    };
    let Ok(response) = http.get(CATALOG_URL).send().await else {
        return;
    };
    if !response.status().is_success() {
        return;
    }
    let Ok(bytes) = response.bytes().await else {
        return;
    };
    let Ok(catalog) = serde_json::from_slice::<Value>(&bytes) else {
        return;
    };
    let found = windows(&catalog);
    if found.is_empty() {
        return;
    }
    let sorted: BTreeMap<String, u64> = found
        .iter()
        .map(|(id, window)| (id.clone(), *window))
        .collect();
    let Ok(bytes) = serde_json::to_vec(&sorted) else {
        return;
    };
    let _guard = LOCK.lock().expect("catalog cache lock poisoned");
    let _ = crate::fs_atomic::write(&path, &bytes, None);
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::test_temp::{Home, TempDir};

    use super::*;

    #[test]
    fn ids_are_normalized_and_the_common_window_wins() {
        let catalog = json!({
            "one": {"models": {
                "Org/Model-A": {"limit": {"context": 1000}},
                "model-a": {"limit": {"context": 1000}}
            }},
            "two": {"models": {
                "Model-A": {"limit": {"context": 2000}},
                "no-limit": {"name": "nothing"},
                "zero": {"limit": {"context": 0}}
            }}
        });
        let found = windows(&catalog);
        assert_eq!(found.get("model-a"), Some(&1000));
        assert_eq!(found.get("no-limit"), None);
        assert_eq!(found.get("zero"), None);
    }

    #[test]
    fn a_tie_takes_the_larger_window() {
        let catalog = json!({
            "one": {"models": {"Tie": {"limit": {"context": 4096}}}},
            "two": {"models": {"other/tie": {"limit": {"context": 8192}}}}
        });
        assert_eq!(windows(&catalog)["tie"], 8192);
    }

    #[test]
    fn lookup_reads_the_map_from_the_current_home() {
        let dir = TempDir::new("killi-catalog-cache");
        let _home = Home::set(dir.path());
        let path = cache_path(FILE);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, r#"{"model-x":131072}"#).unwrap();
        assert_eq!(lookup("other/model-x"), Some(131072));
        assert_eq!(lookup("model-y"), None);
    }
}
