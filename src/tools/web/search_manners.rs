use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use super::Hit;

const GAP: Duration = Duration::from_secs(1);
const REST: Duration = Duration::from_secs(5 * 60);
const KEEP: Duration = Duration::from_secs(10 * 60);
const CACHE: usize = 32;

#[derive(Default)]
struct Manners {
    next: HashMap<String, Instant>,
    rest: HashMap<String, Instant>,
    gone: HashSet<String>,
    cache: VecDeque<(String, Instant, Vec<Hit>)>,
}

fn manners() -> &'static Mutex<Manners> {
    static MANNERS: OnceLock<Mutex<Manners>> = OnceLock::new();
    MANNERS.get_or_init(Mutex::default)
}

fn lock() -> MutexGuard<'static, Manners> {
    manners()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub(super) async fn wait(origin: &str) {
    let ready = {
        let mut state = lock();
        let now = Instant::now();
        let slot = state.next.get(origin).copied().unwrap_or(now).max(now);
        state.next.insert(origin.to_string(), slot + GAP);
        slot
    };
    let now = Instant::now();
    let wait = ready.saturating_duration_since(now);
    if !wait.is_zero() {
        tokio::time::sleep(wait).await;
    }
}

pub(super) fn hold(origin: &str, wait: Duration) {
    let mut state = lock();
    let until = Instant::now() + wait;
    let slot = state.next.get(origin).copied().unwrap_or(until).max(until);
    state.next.insert(origin.to_string(), slot);
}

pub(super) fn resting(origin: &str) -> bool {
    let mut state = lock();
    let now = Instant::now();
    match state.rest.get(origin).copied() {
        Some(until) if until > now => true,
        Some(_) => {
            state.rest.remove(origin);
            false
        }
        None => false,
    }
}

pub(super) fn rest(origin: &str) {
    lock()
        .rest
        .insert(origin.to_string(), Instant::now() + REST);
}

pub(super) fn gone(origin: &str) -> bool {
    lock().gone.contains(origin)
}

pub(super) fn leave(origin: &str) {
    lock().gone.insert(origin.to_string());
}

pub(super) fn cached(key: &str) -> Option<Vec<Hit>> {
    let mut state = lock();
    let now = Instant::now();
    state
        .cache
        .retain(|(_, at, _)| now.saturating_duration_since(*at) < KEEP);
    state
        .cache
        .iter()
        .find(|(k, _, _)| k == key)
        .map(|(_, _, found)| found.clone())
}

pub(super) fn remember(key: &str, found: &[Hit]) {
    let mut state = lock();
    state.cache.retain(|(k, _, _)| k != key);
    state
        .cache
        .push_back((key.to_string(), Instant::now(), found.to_vec()));
    while state.cache.len() > CACHE {
        state.cache.pop_front();
    }
}
