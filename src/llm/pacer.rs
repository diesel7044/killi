use std::cell::Cell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::config::ResolvedModel;

use super::error::LONGEST_WAIT;

static ADAPTIVE: OnceLock<Mutex<HashMap<u64, usize>>> = OnceLock::new();
static PARALLEL_CAP: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

pub(crate) fn set_parallel_cap(cap: Option<usize>) {
    PARALLEL_CAP.store(cap.unwrap_or(0), std::sync::atomic::Ordering::Relaxed);
}

pub(crate) fn key_of(model: &ResolvedModel) -> u64 {
    let mut hasher = DefaultHasher::new();
    model.provider.hash(&mut hasher);
    model.key().hash(&mut hasher);
    hasher.finish()
}

fn adaptive() -> &'static Mutex<HashMap<u64, usize>> {
    ADAPTIVE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(crate) fn parallel_limit(key: u64) -> usize {
    let n = *adaptive()
        .lock()
        .expect("adaptive parallelism lock poisoned")
        .get(&key)
        .unwrap_or(&crate::config::DEFAULT_SWARM_PARALLEL);
    let cap = PARALLEL_CAP.load(std::sync::atomic::Ordering::Relaxed);
    if cap == 0 { n } else { n.min(cap) }
}

pub(crate) fn parallel_success(key: u64, waiting: usize) {
    if waiting == 0 {
        return;
    }
    let mut map = adaptive()
        .lock()
        .expect("adaptive parallelism lock poisoned");
    let n = map
        .entry(key)
        .or_insert(crate::config::DEFAULT_SWARM_PARALLEL);
    *n = n.saturating_add(1);
}

pub(crate) fn parallel_rate_limited(key: u64) {
    let mut map = adaptive()
        .lock()
        .expect("adaptive parallelism lock poisoned");
    let n = map
        .entry(key)
        .or_insert(crate::config::DEFAULT_SWARM_PARALLEL);
    *n = (*n / 2).max(1);
}

const BASE: Duration = Duration::from_secs(1);

const MAX: Duration = Duration::from_secs(8);

const FLOOR: Duration = Duration::from_millis(100);

pub(crate) struct Pacer {
    interval: Cell<Duration>,

    next: Cell<Instant>,
    base: Duration,
    max: Duration,
}

impl Pacer {
    pub(crate) fn new() -> Self {
        Self::built(BASE, MAX)
    }

    #[cfg(test)]
    pub(super) fn scaled(base: Duration, max: Duration) -> Self {
        Self::built(base, max)
    }

    fn built(base: Duration, max: Duration) -> Self {
        Self {
            interval: Cell::new(Duration::ZERO),
            next: Cell::new(Instant::now()),
            base,
            max,
        }
    }

    pub(crate) fn turn(&self) -> Duration {
        let interval = self.interval.get();
        if interval.is_zero() {
            return Duration::ZERO;
        }
        let now = Instant::now();
        let start = self.next.get().max(now);
        self.next.set(start + interval);
        (start - now).min(LONGEST_WAIT)
    }

    pub(crate) fn bump(&self) {
        let interval = match self.interval.get() {
            Duration::ZERO => self.base,
            interval => (interval * 2).min(self.max),
        };
        self.interval.set(interval);
        let next = Instant::now() + interval;
        self.next.set(self.next.get().max(next));
    }

    pub(crate) fn relax(&self) {
        let interval = self.interval.get() * 3 / 4;
        if interval < FLOOR {
            self.interval.set(Duration::ZERO);
            self.next.set(Instant::now());
        } else {
            self.interval.set(interval);
        }
    }

    #[cfg(test)]
    pub(super) fn interval(&self) -> Duration {
        self.interval.get()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unpaced_pacer_starts_everything_at_once() {
        let pacer = Pacer::new();
        assert_eq!(pacer.turn(), Duration::ZERO);
        assert_eq!(pacer.turn(), Duration::ZERO);
        assert_eq!(pacer.interval(), Duration::ZERO);
    }

    #[test]
    fn turns_reserve_slots_one_spacing_apart() {
        let pacer = Pacer::new();
        pacer.bump();
        let first = pacer.turn();
        assert!(
            first <= BASE && !first.is_zero(),
            "the first start waits out the spacing: {first:?}"
        );
        let second = pacer.turn();
        let third = pacer.turn();

        let slack = Duration::from_millis(1);
        assert!(BASE - (second - first) < slack);
        assert!(BASE - (third - second) < slack);
    }

    #[test]
    fn bump_doubles_to_the_max_and_relax_reaches_zero() {
        let pacer = Pacer::new();
        pacer.bump();
        assert_eq!(pacer.interval(), BASE);
        for expected in [2, 4, 8, 8, 8] {
            pacer.bump();
            assert_eq!(pacer.interval(), Duration::from_secs(expected));
        }
        pacer.relax();
        assert_eq!(pacer.interval(), Duration::from_secs(6));
        pacer.relax();
        assert_eq!(pacer.interval(), Duration::from_millis(4_500));
        let mut shrinks = 2;
        while !pacer.interval().is_zero() {
            pacer.relax();
            shrinks += 1;
            assert!(shrinks < 20, "the spacing reaches zero");
        }

        pacer.bump();
        assert_eq!(pacer.interval(), BASE);
        assert!(pacer.turn() <= BASE);
    }

    #[test]
    fn a_late_request_starts_at_once_and_no_wait_exceeds_the_longest() {
        let pacer = Pacer::new();
        pacer.bump();
        pacer.interval.set(Duration::from_secs(120));
        assert!(pacer.turn() <= Duration::from_secs(1));
        assert_eq!(pacer.turn(), LONGEST_WAIT);
        pacer.next.set(Instant::now() - Duration::from_secs(1));
        assert_eq!(pacer.turn(), Duration::ZERO);
    }

    #[test]
    fn adaptive_parallelism_starts_at_eight_grows_on_success_and_halves_on_429() {
        set_parallel_cap(None);
        let key = 123_456;
        assert_eq!(parallel_limit(key), 8);
        parallel_success(key, 0);
        assert_eq!(parallel_limit(key), 8, "no growth without work waiting");
        parallel_success(key, 5);
        assert_eq!(parallel_limit(key), 9);
        parallel_rate_limited(key);
        assert_eq!(parallel_limit(key), 4);
        parallel_rate_limited(key);
        parallel_rate_limited(key);
        assert_eq!(parallel_limit(key), 1);
        set_parallel_cap(Some(3));
        assert_eq!(parallel_limit(key), 1);
        parallel_success(key, 2);
        assert_eq!(parallel_limit(key), 2);
        parallel_success(key, 2);
        assert_eq!(
            parallel_limit(key),
            3,
            "the configured cap is the upper bound"
        );
        set_parallel_cap(None);
    }
}
