use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

const ENTRIES: usize = 16;
const BYTES: usize = 8 * 1024 * 1024;
const TTL: Duration = Duration::from_secs(600);

#[derive(Default)]
pub(super) struct Cache {
    entries: VecDeque<Entry>,
}

struct Entry {
    url: String,
    at: Instant,
    text: String,
}

static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();

fn cache() -> &'static Mutex<Cache> {
    CACHE.get_or_init(|| Mutex::new(Cache::default()))
}

fn lock() -> MutexGuard<'static, Cache> {
    cache().lock().unwrap_or_else(|e| e.into_inner())
}

pub(super) fn get(url: &str) -> Option<String> {
    lock().get(url, Instant::now(), TTL)
}

pub(super) fn put(url: &str, text: &str) {
    lock().put(url, text, Instant::now(), ENTRIES, BYTES, TTL);
}

impl Cache {
    pub(super) fn get(&mut self, url: &str, now: Instant, ttl: Duration) -> Option<String> {
        let at = self.entries.iter().position(|e| e.url == url)?;
        let mut entry = self.entries.remove(at)?;
        if now.saturating_duration_since(entry.at) > ttl {
            return None;
        }
        let text = entry.text.clone();
        entry.at = now;
        self.entries.push_back(entry);
        Some(text)
    }

    pub(super) fn put(
        &mut self,
        url: &str,
        text: &str,
        now: Instant,
        entries: usize,
        bytes: usize,
        ttl: Duration,
    ) {
        if text.len() > bytes {
            return;
        }
        self.entries
            .retain(|e| e.url != url && now.saturating_duration_since(e.at) <= ttl);
        self.entries.push_back(Entry {
            url: url.to_string(),
            at: now,
            text: text.to_string(),
        });
        while self.entries.len() > entries || self.bytes() > bytes {
            if self.entries.pop_front().is_none() {
                break;
            }
        }
    }

    pub(super) fn bytes(&self) -> usize {
        self.entries
            .iter()
            .map(|e| e.text.len() + e.url.len())
            .sum()
    }
}
