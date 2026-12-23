use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime};

use ring::digest;
use serde::Deserialize;

const NO_PREFER: usize = usize::MAX;
const FIRST_REST: Duration = Duration::from_secs(60);
const LONGEST_REST: Duration = Duration::from_secs(3600);

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum KeyPick {
    #[default]
    Failover,
    Rotate,
}

impl KeyPick {
    pub fn label(self) -> &'static str {
        match self {
            KeyPick::Failover => "failover",
            KeyPick::Rotate => "rotate",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeyFailure {
    RateLimited,
    Quota,
    Auth,
}

impl KeyFailure {
    fn label(self) -> &'static str {
        match self {
            KeyFailure::RateLimited => "rate-limited",
            KeyFailure::Quota => "out of quota",
            KeyFailure::Auth => "rejected",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Availability {
    Usable,
    Until(Instant),
    Off,
    Wrong,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeySource {
    First,
    Env(usize),
    Inline(usize),
    Named(usize),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyInfo {
    pub value: String,
    pub name: Option<String>,
    pub env: Option<String>,
    pub off: bool,
    pub fingerprint: String,
}

impl KeyInfo {
    pub fn new(
        value: impl Into<String>,
        name: Option<String>,
        env: Option<String>,
        off: bool,
    ) -> Self {
        let value = value.into();
        let fingerprint = fingerprint(&value);
        Self {
            value,
            name,
            env,
            off,
            fingerprint,
        }
    }

    pub fn label(&self) -> String {
        if let Some(name) = self.name.as_deref().filter(|name| !name.trim().is_empty()) {
            return name.to_string();
        }
        if let Some(env) = self.env.as_deref().filter(|env| !env.trim().is_empty()) {
            return format!("${env}");
        }
        masked_tail(&self.value)
    }
}

impl From<String> for KeyInfo {
    fn from(value: String) -> Self {
        Self::new(value, None, None, false)
    }
}

impl From<&str> for KeyInfo {
    fn from(value: &str) -> Self {
        Self::new(value, None, None, false)
    }
}

impl From<&crate::config::NamedKey> for KeyInfo {
    fn from(named: &crate::config::NamedKey) -> Self {
        let (value, env) = match (&named.key, &named.key_env) {
            (Some(key), _) => (key.clone(), named.key_env.clone()),
            (None, Some(var)) => (std::env::var(var).unwrap_or_default(), Some(var.clone())),
            (None, None) => (String::new(), None),
        };
        let _ = env;
        Self::new(value, named.name.clone(), named.key_env.clone(), named.off)
    }
}

pub fn fingerprint(value: &str) -> String {
    if value.is_empty() {
        return String::new();
    }
    let digest = digest::digest(&digest::SHA256, value.as_bytes());
    digest.as_ref()[..6]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn masked_tail(value: &str) -> String {
    if value.is_empty() {
        return "(unset)".to_string();
    }
    let tail: String = value
        .chars()
        .rev()
        .take(4)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    format!("…{tail}")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct KeyRow {
    pub label: String,
    pub state: String,
    pub sessions: usize,
    pub fingerprint: String,
    pub off: bool,
    pub wrong: bool,
}

#[derive(Default)]
struct Inner {
    provider: String,
    keys: Vec<KeyInfo>,
    states: Vec<Availability>,
    current: usize,
    pick: KeyPick,
    started: bool,
    rests: Vec<u32>,
}

impl Inner {
    fn usable(&mut self, index: usize) -> bool {
        let ready = match self.states.get(index) {
            Some(Availability::Usable) => true,
            Some(Availability::Until(deadline)) => *deadline <= Instant::now(),
            _ => false,
        };
        if ready && matches!(self.states.get(index), Some(Availability::Until(_))) {
            self.states[index] = Availability::Usable;
        }
        ready
    }

    fn next_usable(&mut self, start: usize) -> Option<usize> {
        let len = self.keys.len();
        if len == 0 {
            return None;
        }
        (0..len)
            .map(|step| (start + step) % len)
            .find(|index| self.usable(*index))
    }

    fn least_used(&mut self) -> Option<usize> {
        let counts = crate::live::key_counts();
        let len = self.keys.len();
        if len == 0 {
            return None;
        }
        let start = self.current.min(len - 1);
        let mut best: Option<(usize, usize)> = None;
        for step in 0..len {
            let index = (start + step) % len;
            if !self.usable(index) {
                continue;
            }
            let count = counts
                .get(&(self.provider.clone(), self.keys[index].fingerprint.clone()))
                .copied()
                .unwrap_or(0);
            if best.is_none_or(|(fewest, _)| count < fewest) {
                best = Some((count, index));
            }
        }
        let index = best.map(|(_, index)| index)?;
        self.current = index;
        Some(index)
    }

    fn sync(&mut self, provider: &str, keys: Vec<KeyInfo>, pick: KeyPick) {
        let previous: HashMap<String, (String, Availability, u32)> = self
            .keys
            .iter()
            .zip(self.states.iter().zip(self.rests.iter()))
            .map(|(key, (state, rests))| {
                (key.fingerprint.clone(), (key.value.clone(), *state, *rests))
            })
            .collect();
        let current = self
            .keys
            .get(self.current)
            .map(|key| key.fingerprint.clone());
        self.provider = provider.to_string();
        self.current = current
            .and_then(|fingerprint| {
                keys.iter()
                    .position(|other| !fingerprint.is_empty() && other.fingerprint == fingerprint)
            })
            .unwrap_or(0);
        self.states = keys
            .iter()
            .map(|key| match previous.get(&key.fingerprint) {
                Some((old_value, Availability::Wrong, _)) if old_value == &key.value => {
                    Availability::Wrong
                }
                Some((_, state, _)) if key.off => *state,
                Some((_, state, _)) => match state {
                    Availability::Off | Availability::Wrong => Availability::Usable,
                    other => *other,
                },
                None => {
                    if key.off {
                        Availability::Off
                    } else {
                        Availability::Usable
                    }
                }
            })
            .collect();
        self.rests = keys
            .iter()
            .map(|key| {
                previous
                    .get(&key.fingerprint)
                    .map_or(0, |(_, _, rests)| *rests)
            })
            .collect();
        for (key, state) in keys.iter().zip(self.states.iter_mut()) {
            if key.off && !matches!(state, Availability::Wrong) {
                *state = Availability::Off;
            }
        }
        self.keys = keys;
        self.pick = pick;
        if self.current < self.keys.len()
            && !self.usable(self.current)
            && let Some(next) = self.next_usable(self.current)
        {
            self.current = next;
        }
    }
}

pub struct KeyRing {
    inner: Arc<Mutex<Inner>>,
    prefer: AtomicUsize,
}

impl Clone for KeyRing {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
            prefer: AtomicUsize::new(self.prefer.load(Ordering::Relaxed)),
        }
    }
}

impl Default for KeyRing {
    fn default() -> Self {
        Self::empty("")
    }
}

static RINGS: LazyLock<RwLock<HashMap<String, KeyRing>>> =
    LazyLock::new(|| RwLock::new(HashMap::new()));

impl KeyRing {
    pub(crate) fn shared<S: Into<KeyInfo>>(provider: &str, keys: Vec<S>, pick: KeyPick) -> Self {
        let keys: Vec<KeyInfo> = keys.into_iter().map(Into::into).collect();
        if let Ok(mut rings) = RINGS.write() {
            match rings.get(provider) {
                Some(ring) => {
                    ring.inner
                        .lock()
                        .expect("key ring poisoned")
                        .sync(provider, keys, pick);
                    ring.clone()
                }
                None => {
                    let ring = Self::fresh(provider, keys, pick);
                    rings.insert(provider.to_string(), ring.clone());
                    ring
                }
            }
        } else {
            Self::fresh(provider, keys, pick)
        }
    }

    pub(crate) fn single(provider: &str, key: &str) -> Self {
        let keys = if key.is_empty() {
            Vec::new()
        } else {
            vec![KeyInfo::from(key)]
        };
        Self::fresh(provider, keys, KeyPick::Failover)
    }

    pub(crate) fn empty(provider: &str) -> Self {
        Self::fresh(provider, Vec::new(), KeyPick::Failover)
    }

    pub(crate) fn fresh(provider: &str, keys: Vec<KeyInfo>, pick: KeyPick) -> Self {
        let states = keys
            .iter()
            .map(|key| {
                if key.off {
                    Availability::Off
                } else {
                    Availability::Usable
                }
            })
            .collect();
        let rests = vec![0; keys.len()];
        Self {
            inner: Arc::new(Mutex::new(Inner {
                provider: provider.to_string(),
                keys,
                states,
                current: 0,
                pick,
                started: false,
                rests,
            })),
            prefer: AtomicUsize::new(NO_PREFER),
        }
    }

    pub fn pinned(&self, index: usize) -> Self {
        Self {
            inner: self.inner.clone(),
            prefer: AtomicUsize::new(index),
        }
    }

    #[cfg(test)]
    pub fn least_used(&self) -> usize {
        let mut inner = self.lock();
        inner.least_used().unwrap_or_else(|| {
            let len = inner.keys.len();
            if len == 0 {
                0
            } else {
                inner.current.min(len - 1)
            }
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().expect("key ring poisoned")
    }

    #[cfg(test)]
    pub(crate) fn forget(provider: &str) {
        if let Ok(mut rings) = RINGS.write() {
            rings.remove(provider);
        }
    }

    #[cfg(test)]
    pub(crate) fn mark_off(&self, index: usize) {
        let mut inner = self.lock();
        inner.states[index] = Availability::Off;
    }

    fn chosen(&self) -> Option<(usize, String)> {
        let mut inner = self.lock();
        let len = inner.keys.len();
        if len == 0 {
            return None;
        }
        let prefer = self.prefer.load(Ordering::Relaxed);
        if prefer != NO_PREFER && prefer < len && inner.usable(prefer) {
            return Some((prefer, inner.keys[prefer].value.clone()));
        }
        if let Some(index) = inner.least_used() {
            self.prefer.store(index, Ordering::Relaxed);
            return Some((index, inner.keys[index].value.clone()));
        }
        if let Some(index) = inner
            .states
            .iter()
            .position(|state| matches!(state, Availability::Until(_)))
        {
            self.prefer.store(index, Ordering::Relaxed);
            return Some((index, inner.keys[index].value.clone()));
        }
        None
    }

    pub(crate) fn current(&self) -> Option<String> {
        self.chosen().map(|(_, key)| key)
    }

    pub(crate) fn current_index(&self) -> usize {
        self.chosen().map_or(0, |(index, _)| index)
    }

    pub(crate) fn current_number(&self) -> usize {
        self.current_index() + 1
    }

    pub(crate) fn current_fingerprint(&self) -> Option<String> {
        self.chosen()
            .map(|(index, _)| self.lock().keys[index].fingerprint.clone())
    }

    pub(crate) fn current_label(&self) -> Option<String> {
        self.chosen()
            .map(|(index, _)| self.lock().keys[index].label())
    }

    pub(crate) fn len(&self) -> usize {
        self.lock().keys.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.lock().keys.is_empty()
    }

    pub(crate) fn rotate_if_needed(&self) {
        let mut inner = self.lock();
        if inner.pick != KeyPick::Rotate || inner.keys.is_empty() {
            return;
        }
        if !inner.started {
            inner.started = true;
            return;
        }
        let next = (inner.current + 1) % inner.keys.len();
        if let Some(index) = inner.next_usable(next) {
            inner.current = index;
            self.prefer.store(index, Ordering::Relaxed);
        }
    }

    pub(crate) fn failed(
        &self,
        index: usize,
        kind: KeyFailure,
        wait: Option<Duration>,
    ) -> Option<String> {
        let mut inner = self.lock();
        let len = inner.keys.len();
        if index >= len {
            return None;
        }
        let start = if inner.current == index {
            (index + 1) % len
        } else {
            inner.current
        };
        let next = if len > 1 {
            (0..len)
                .map(|step| (start + step) % len)
                .filter(|candidate| *candidate != index)
                .find(|candidate| inner.usable(*candidate))
        } else {
            None
        };
        let state = match kind {
            KeyFailure::RateLimited | KeyFailure::Quota => {
                let wait = wait.unwrap_or_else(|| {
                    let rests = inner.rests[index];
                    inner.rests[index] = rests.saturating_add(1);
                    FIRST_REST
                        .saturating_mul(1u32.checked_shl(rests.min(6)).unwrap_or(64))
                        .min(LONGEST_REST)
                });
                Availability::Until(Instant::now() + wait)
            }
            KeyFailure::Auth => Availability::Wrong,
        };
        inner.states[index] = state;
        let next = next?;
        inner.current = next;
        Some(format!(
            "{}: key {} {}, now using key {} of {}",
            inner.provider,
            index + 1,
            kind.label(),
            next + 1,
            len
        ))
    }

    pub(crate) fn shortest_rest(&self) -> Option<Duration> {
        let inner = self.lock();
        inner
            .states
            .iter()
            .filter_map(|state| match state {
                Availability::Until(deadline) => {
                    Some(deadline.saturating_duration_since(Instant::now()))
                }
                _ => None,
            })
            .min()
    }

    pub(crate) fn status(&self) -> Vec<String> {
        self.rows()
            .into_iter()
            .enumerate()
            .map(|(index, row)| {
                format!(
                    "key {}: {} — {}, {} live session(s)",
                    index + 1,
                    row.label,
                    row.state,
                    row.sessions
                )
            })
            .collect()
    }

    pub(crate) fn rows(&self) -> Vec<KeyRow> {
        let mut inner = self.lock();
        let counts = crate::live::key_counts();
        let prefer = self.prefer.load(Ordering::Relaxed);
        let current = if prefer != NO_PREFER {
            prefer
        } else {
            inner.current
        };
        (0..inner.keys.len())
            .map(|index| {
                let _ = inner.usable(index);
                let state = match inner.states[index] {
                    Availability::Usable => {
                        if index == current {
                            "works, in use".to_string()
                        } else {
                            "works".to_string()
                        }
                    }
                    Availability::Until(deadline) => format!(
                        "resting until {}",
                        clock_hhmm(deadline.saturating_duration_since(Instant::now()))
                    ),
                    Availability::Wrong => "wrong key".to_string(),
                    Availability::Off => "switched off".to_string(),
                };
                KeyRow {
                    label: inner.keys[index].label(),
                    state,
                    sessions: counts
                        .get(&(
                            inner.provider.clone(),
                            inner.keys[index].fingerprint.clone(),
                        ))
                        .copied()
                        .unwrap_or(0),
                    fingerprint: inner.keys[index].fingerprint.clone(),
                    off: inner.states[index] == Availability::Off,
                    wrong: inner.states[index] == Availability::Wrong,
                }
            })
            .collect()
    }

    pub(crate) fn summary(&self) -> String {
        let inner = self.lock();
        format!("<{} keys, current {}>", inner.keys.len(), inner.current + 1)
    }
}

fn clock_hhmm(wait: Duration) -> String {
    let Some(target) = SystemTime::now().checked_add(wait) else {
        return "later".to_string();
    };
    let Ok(secs) = target.duration_since(SystemTime::UNIX_EPOCH) else {
        return "later".to_string();
    };
    let mut raw = secs.as_secs() as libc::time_t;
    let mut tm = std::mem::MaybeUninit::<libc::tm>::uninit();
    // SAFETY: localtime_r writes the whole tm and returns a pointer to it; it is thread-safe.
    let ok = unsafe { !libc::localtime_r(&raw, tm.as_mut_ptr()).is_null() };
    if !ok {
        return "later".to_string();
    }
    // SAFETY: localtime_r succeeded above, so tm is initialized.
    let tm = unsafe { tm.assume_init() };
    let _ = &mut raw;
    format!("{:02}:{:02}", tm.tm_hour, tm.tm_min)
}

impl std::fmt::Debug for KeyRing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.summary())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ring(keys: &[&str]) -> KeyRing {
        KeyRing::fresh(
            "p",
            keys.iter().map(|key| KeyInfo::from(*key)).collect(),
            KeyPick::Failover,
        )
    }

    #[test]
    fn parallel_failures_on_one_key_take_out_only_that_key() {
        let keys = ring(&["a", "b", "c"]);
        let wait = Some(Duration::from_secs(60));
        assert!(keys.failed(0, KeyFailure::RateLimited, wait).is_some());
        assert_eq!(keys.current_index(), 1);
        assert!(keys.failed(0, KeyFailure::RateLimited, wait).is_some());
        assert_eq!(keys.current_index(), 1);
        assert_eq!(keys.current().as_deref(), Some("b"));
        let status = keys.status();
        assert!(status[1].contains("works, in use"), "{status:?}");
        assert!(status[2].contains("works"), "{status:?}");
        assert!(status[0].contains("resting until"), "{status:?}");
    }

    #[test]
    fn with_no_other_usable_key_the_key_still_rests() {
        let keys = ring(&["a", "b"]);
        keys.mark_off(1);
        assert!(keys.failed(0, KeyFailure::RateLimited, None).is_none());
        assert!(keys.status()[0].contains("resting until"));
        assert_eq!(keys.current().as_deref(), Some("a"), "wait out its rest");
    }

    #[test]
    fn a_provider_whose_keys_are_all_off_has_no_key_and_says_so() {
        let keys = ring(&["a", "b"]);
        keys.mark_off(0);
        keys.mark_off(1);
        assert_eq!(keys.current(), None);
        assert_eq!(
            keys.status()[0],
            "key 1: …a — switched off, 0 live session(s)"
        );
    }

    #[test]
    fn no_notice_or_status_line_holds_a_key() {
        let keys = ring(&["sk-secret-one", "sk-secret-two"]);
        let notice = keys.failed(0, KeyFailure::Auth, None).unwrap();
        let lines = [notice, keys.status().join("\n"), keys.summary()];
        assert!(
            lines.iter().all(|line| !line.contains("secret")),
            "{lines:?}"
        );
        assert_eq!(
            keys.status()[0],
            "key 1: …-one — wrong key, 0 live session(s)"
        );
    }

    #[test]
    fn a_pinned_handle_keeps_its_key_without_moving_the_shared_turn() {
        let keys = ring(&["a", "b", "c"]);
        let pinned = keys.pinned(1);
        assert_eq!(keys.current_index(), 0);
        assert_eq!(pinned.current().as_deref(), Some("b"));
        assert_eq!(pinned.current_index(), 1);
        assert_eq!(keys.current_index(), 0, "the shared turn stayed on key 1");
        assert_eq!(keys.current().as_deref(), Some("a"));
        assert!(pinned.status()[1].contains("in use"));

        assert!(
            keys.failed(1, KeyFailure::RateLimited, Some(Duration::from_millis(20)))
                .is_some()
        );
        assert_eq!(pinned.current().as_deref(), Some("a"));
        assert_eq!(pinned.current_index(), 0);
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(
            pinned.current().as_deref(),
            Some("a"),
            "the handle stays on its fallback key"
        );
        assert_eq!(pinned.current_index(), 0);
        assert_eq!(keys.current_index(), 0, "the turn is still shared");
        assert_eq!(
            keys.pinned(1).current().as_deref(),
            Some("b"),
            "a new handle sees the key again"
        );
    }

    #[test]
    fn a_rest_doubles_up_to_an_hour_and_a_rejected_key_stays_wrong() {
        let keys = ring(&["a", "b"]);
        assert!(keys.failed(0, KeyFailure::RateLimited, None).is_some());
        let wait = keys.shortest_rest().unwrap();
        assert!((59..=60).contains(&wait.as_secs()), "{wait:?}");
        assert!(keys.failed(0, KeyFailure::RateLimited, None).is_some());
        let wait = keys.shortest_rest().unwrap();
        assert!((119..=120).contains(&wait.as_secs()), "{wait:?}");
        for _ in 0..10 {
            let _ = keys.failed(0, KeyFailure::RateLimited, None);
        }
        assert!((3599..=3600).contains(&keys.shortest_rest().unwrap().as_secs()));
        assert!(keys.failed(1, KeyFailure::Auth, None).is_none());
        assert!(keys.status()[1].contains("wrong key"));
        assert_eq!(
            keys.current().as_deref(),
            Some("a"),
            "the resting key is kept so the caller waits out its rest, not the wrong key"
        );
    }

    #[test]
    fn fingerprint_and_labels_never_expose_a_key() {
        assert_eq!(fingerprint("same-key"), fingerprint("same-key"));
        assert_ne!(fingerprint("same-key"), fingerprint("other-key"));
        assert!(!fingerprint("same-key").contains("same"));
        let info = KeyInfo::new("sk-very-secret-1234", Some("work".into()), None, false);
        assert_eq!(info.label(), "work");
        assert_eq!(
            KeyInfo::new("sk-very-secret-1234", None, None, false).label(),
            "…1234"
        );
        assert_eq!(
            KeyInfo::new("", None, Some("MY_KEY".into()), false).label(),
            "$MY_KEY"
        );
    }
}
