use std::collections::HashMap;
use std::fs;
use std::sync::{LazyLock, RwLock};

use serde::{Deserialize, Serialize};

use super::cache_path;

const FILE: &str = "learned-windows.json";
const FITS_FILE: &str = "memory-fits.json";
const FIT_LIFETIME_SECS: u64 = 24 * 60 * 60;

fn read() -> HashMap<String, u64> {
    fs::read_to_string(cache_path(FILE))
        .ok()
        .and_then(|text| serde_json::from_str::<HashMap<String, u64>>(&text).ok())
        .unwrap_or_default()
}

#[derive(Clone, Copy, Serialize, Deserialize)]
struct FitEntry {
    tokens: u64,
    at: u64,
}

fn read_fits() -> HashMap<String, FitEntry> {
    fs::read_to_string(cache_path(FITS_FILE))
        .ok()
        .and_then(|text| serde_json::from_str::<HashMap<String, FitEntry>>(&text).ok())
        .unwrap_or_default()
}

fn write_fits(map: &HashMap<String, FitEntry>) {
    if let Ok(bytes) = serde_json::to_vec(map) {
        let _ = crate::fs_atomic::write(&cache_path(FITS_FILE), &bytes, None);
    }
}

type MemoryFitKey = (String, Option<usize>);
type MemoryFits = RwLock<HashMap<MemoryFitKey, FitEntry>>;

static MEMORY_FITS: LazyLock<MemoryFits> = LazyLock::new(|| RwLock::new(HashMap::new()));

pub(crate) fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0)
}

fn fresh(entry: &FitEntry, now: u64) -> bool {
    now.saturating_sub(entry.at) < FIT_LIFETIME_SECS
}

fn entry_name(alias: &str, key: Option<usize>) -> String {
    match key {
        Some(number) => format!("{alias}#{number}"),
        None => alias.to_string(),
    }
}

fn entry_names(alias: &str, key: Option<usize>) -> Vec<String> {
    match key {
        Some(number) => vec![format!("{alias}#{number}"), alias.to_string()],
        None => vec![alias.to_string()],
    }
}

fn fit_keys(alias: &str, key: Option<usize>) -> Vec<MemoryFitKey> {
    match key {
        Some(_) => vec![(alias.to_string(), key), (alias.to_string(), None)],
        None => vec![(alias.to_string(), None)],
    }
}

pub(crate) fn key_for(model: &super::ResolvedModel) -> Option<usize> {
    model.key_number.or_else(|| {
        model
            .keys
            .as_ref()
            .filter(|ring| !ring.is_empty())
            .map(|ring| ring.current_number())
    })
}

pub(crate) fn fit_for(model: &super::ResolvedModel) -> Option<u64> {
    lookup_fit(&model.alias, key_for(model))
}

pub(crate) fn raise_fit_for(model: &super::ResolvedModel, tokens: u64) {
    raise_fit(&model.alias, key_for(model), tokens);
}

pub(crate) fn lookup(alias: &str) -> Option<u64> {
    read().get(alias).copied()
}

pub(crate) fn lookup_window(alias: &str, key: Option<usize>) -> Option<u64> {
    let map = read();
    entry_names(alias, key)
        .iter()
        .find_map(|name| map.get(name).copied())
}

pub(crate) fn lookup_fit(alias: &str, key: Option<usize>) -> Option<u64> {
    lookup_fit_at(alias, key, now_secs())
}

pub(crate) fn lookup_fit_at(alias: &str, key: Option<usize>, now: u64) -> Option<u64> {
    let mut best: Option<FitEntry> = None;
    let mut keep = |entry: &FitEntry| {
        if fresh(entry, now) && best.is_none_or(|old| entry.at > old.at) {
            best = Some(*entry);
        }
    };
    if let Ok(map) = MEMORY_FITS.read() {
        for fit_key in fit_keys(alias, key) {
            if let Some(entry) = map.get(&fit_key) {
                keep(entry);
            }
        }
    }
    let map = read_fits();
    for name in entry_names(alias, key) {
        if let Some(entry) = map.get(&name) {
            keep(entry);
        }
    }
    best.map(|entry| entry.tokens)
}

pub(crate) fn remember(alias: &str, window: u64) {
    remember_key(alias, None, window, false);
}

pub(crate) fn remember_key(alias: &str, key: Option<usize>, window: u64, memory_fit: bool) {
    if memory_fit {
        remember_fit(alias, key, window);
        return;
    }
    if window == 0 {
        return;
    }
    let name = entry_name(alias, key);
    let mut map = read();
    if map.get(&name).is_some_and(|known| *known <= window) {
        return;
    }
    map.insert(name, window);
    if let Ok(bytes) = serde_json::to_vec(&map) {
        let _ = crate::fs_atomic::write(&cache_path(FILE), &bytes, None);
    }
}

pub(crate) fn remember_fit(alias: &str, key: Option<usize>, tokens: u64) {
    remember_fit_at(alias, key, tokens, now_secs());
}

pub(crate) fn remember_fit_at(alias: &str, key: Option<usize>, tokens: u64, now: u64) {
    if tokens == 0 {
        return;
    }
    if let Ok(mut map) = MEMORY_FITS.write() {
        map.insert((alias.to_string(), key), FitEntry { tokens, at: now });
    }
    let mut map = read_fits();
    map.retain(|_, entry| fresh(entry, now));
    map.insert(entry_name(alias, key), FitEntry { tokens, at: now });
    write_fits(&map);
}

pub(crate) fn raise_fit(alias: &str, key: Option<usize>, tokens: u64) {
    raise_fit_at(alias, key, tokens, now_secs());
}

pub(crate) fn raise_fit_at(alias: &str, key: Option<usize>, tokens: u64, now: u64) -> bool {
    if tokens == 0 {
        return false;
    }
    let mut raised = false;
    if let Ok(mut map) = MEMORY_FITS.write() {
        for fit_key in fit_keys(alias, key) {
            if let Some(entry) = map.get_mut(&fit_key)
                && fresh(entry, now)
                && tokens > entry.tokens
            {
                entry.tokens = tokens;
                raised = true;
            }
        }
    }
    let mut map = read_fits();
    for name in entry_names(alias, key) {
        if let Some(entry) = map.get_mut(&name)
            && fresh(entry, now)
            && tokens > entry.tokens
        {
            entry.tokens = tokens;
            raised = true;
        }
    }
    if raised {
        map.retain(|_, entry| fresh(entry, now));
        write_fits(&map);
    }
    raised
}

#[cfg(test)]
pub(crate) fn clear_process_fits() {
    if let Ok(mut map) = MEMORY_FITS.write() {
        map.clear();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Fit {
    pub needs: Option<u64>,
    pub fits: Option<u64>,
    pub memory_fit: bool,
}

fn next_number(text: &str) -> Option<u64> {
    let mut digits = String::new();
    for c in text.chars().take(64) {
        match c {
            '0'..='9' => digits.push(c),
            ',' | '_' if !digits.is_empty() => {}
            _ if !digits.is_empty() => break,
            _ => {}
        }
    }
    digits.parse().ok().filter(|n| *n > 0)
}

fn number_after(text: &str, phrase: &str) -> Option<u64> {
    text.find(phrase)
        .and_then(|at| next_number(&text[at + phrase.len()..]))
}

fn json_number(text: &str, key: &str) -> Option<u64> {
    let quoted = format!("\"{key}\"");
    text.find(&quoted)
        .and_then(|at| text[at + quoted.len()..].trim_start().strip_prefix(':'))
        .and_then(|rest| next_number(rest.trim_start()))
}

const LIMIT_PHRASES: [&str; 10] = [
    "maximum context length",
    "max context length",
    "maximum context window",
    "max context window",
    "context length of",
    "context window of",
    "context length is",
    "context window is",
    "context limit of",
    "maximum context",
];

pub(crate) fn parse_fit(body: &str) -> Option<Fit> {
    let lower = body.to_ascii_lowercase().replace('_', " ");
    let gateway_type =
        lower.contains("context does not fit") || lower.contains("context length exceeded");
    let kv_fit = lower.contains("tokens fit")
        || lower.contains("not enough free memory")
        || lower.contains("kv cache");
    let engine = lower.contains("exceeds the available context size")
        || (lower.contains("input tokens") && lower.contains("configured limit"));
    let known_overflow = LIMIT_PHRASES.iter().any(|p| lower.contains(p))
        || lower.contains("prompt is too long")
        || lower.contains("input is too long");
    if !(gateway_type || kv_fit || engine || known_overflow) {
        return None;
    }
    let mut needs = json_number(&lower, "needs");
    let mut fits = json_number(&lower, "fits");
    let mut memory_fit = false;
    for phrase in ["it needs ", "needs ", "input tokens ("] {
        if needs.is_none()
            && let Some(n) = number_after(&lower, phrase)
        {
            needs = Some(n);
        }
    }
    if fits.is_none()
        && let Some(n) = number_before(&lower, "tokens fit")
    {
        fits = Some(n);
    }
    if fits.is_none()
        && let Some(n) = number_after(&lower, "configured limit of")
    {
        fits = Some(n);
    }
    if lower.contains("not enough free memory")
        || lower.contains("kv cache")
        || lower.contains("tokens fit")
    {
        memory_fit = true;
    }
    if fits.is_none() {
        for phrase in LIMIT_PHRASES {
            if let Some(window) = number_after(&lower, phrase) {
                fits = Some(window);
                memory_fit = false;
                break;
            }
        }
    }
    if fits.is_none()
        && (lower.contains("prompt is too long") || lower.contains("input is too long"))
    {
        fits = lower.find('>').and_then(|at| next_number(&lower[at + 1..]));
    }
    Some(Fit {
        needs,
        fits,
        memory_fit,
    })
}

fn number_before(text: &str, phrase: &str) -> Option<u64> {
    let at = text.find(phrase)?;
    let prefix = text[..at].trim_end();
    let mut digits = String::new();
    for c in prefix.chars().rev().take(64) {
        match c {
            '0'..='9' => digits.push(c),
            ',' | '_' if !digits.is_empty() => {}
            _ if !digits.is_empty() => break,
            _ => {}
        }
    }
    digits
        .chars()
        .rev()
        .collect::<String>()
        .parse()
        .ok()
        .filter(|n| *n > 0)
}

pub(crate) fn parse_limit(body: &str) -> Option<u64> {
    let lower = body.to_ascii_lowercase();
    if !(lower.contains("prompt is too long") || lower.contains("input is too long"))
        && lower.contains("max_tokens")
        && !lower.contains("context")
    {
        return None;
    }
    let fit = parse_fit(body)?;
    if fit.memory_fit {
        return fit.fits;
    }
    match (fit.needs, fit.fits) {
        (Some(needs), Some(fits)) if needs > fits => Some(fits),
        (None, Some(fits)) => Some(fits),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use crate::test_temp::{Home, TempDir};

    use super::*;

    #[test]
    fn overflow_bodies_give_the_maximum_not_the_prompt_size() {
        let cases = [
            (
                "This model's maximum context length is 131072 tokens. You sent 140000.",
                Some(131072),
            ),
            ("HTTP 400: context length of 65536", Some(65536)),
            ("context window of 200000 tokens", Some(200000)),
            (
                "prompt is too long: 210000 tokens > 200000 maximum",
                Some(200000),
            ),
            ("context_length is 32768", Some(32768)),
            ("maximum context length is 1,310,72", Some(131072)),
            ("HTTP 400: too many tokens in this request", None),
            ("max_tokens: 50000 > 32768", None),
            ("max_tokens exceeds the maximum tokens 8192", None),
            (
                "request exceeds the token limit of 4096 output tokens",
                None,
            ),
            ("prompt is too long: 210000 tokens > maximum", None),
            ("", None),
        ];
        for (body, expected) in cases {
            assert_eq!(parse_limit(body), expected, "{body}");
        }
    }

    #[test]
    fn only_a_smaller_window_replaces_a_learned_one() {
        let dir = TempDir::new("killi-learned-windows");
        let _home = Home::set(dir.path());
        remember("go/model", 100_000);
        assert_eq!(lookup("go/model"), Some(100_000));
        remember("go/model", 200_000);
        assert_eq!(lookup("go/model"), Some(100_000));
        remember("go/model", 50_000);
        assert_eq!(lookup("go/model"), Some(50_000));
        let text = std::fs::read_to_string(cache_path(FILE)).unwrap();
        let map: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(map, json!({"go/model": 50000}));
    }

    #[test]
    fn gateway_and_engine_refusals_carry_needs_and_fits() {
        let fit = parse_fit(
            r#"{"error":{"type":"context_does_not_fit","code":"context_length_exceeded","message":"too big","needs":180000,"fits":161792}}"#,
        )
        .unwrap();
        assert_eq!(fit.needs, Some(180_000));
        assert_eq!(fit.fits, Some(161_792));
        assert!(!fit.memory_fit);

        let fit = parse_fit(
            "not enough free memory for the KV cache of this request: it needs 171650 tokens, 161792 tokens fit",
        )
        .unwrap();
        assert_eq!(fit.needs, Some(171_650));
        assert_eq!(fit.fits, Some(161_792));
        assert!(fit.memory_fit);

        let fit =
            parse_fit("not enough free memory to grow the KV cache: 148480 tokens fit").unwrap();
        assert_eq!(fit.needs, None);
        assert_eq!(fit.fits, Some(148_480));
        assert!(fit.memory_fit);

        let fit = parse_fit("Input tokens (210000) exceed the configured limit of 200000").unwrap();
        assert_eq!(fit.needs, Some(210_000));
        assert_eq!(fit.fits, Some(200_000));
        assert_eq!(
            parse_fit("exceeds the available context size")
                .unwrap()
                .fits,
            None
        );
    }

    #[test]
    fn a_memory_fit_has_its_own_file_and_the_latest_refusal_wins() {
        let dir = TempDir::new("killi-learned-memory-fit");
        let _home = Home::set(dir.path());
        clear_process_fits();
        remember_key("amd/model", Some(1), 161_792, true);
        assert_eq!(lookup_fit("amd/model", Some(1)), Some(161_792));
        assert!(!cache_path(FILE).exists());
        remember_key("amd/model", Some(1), 150_000, true);
        assert_eq!(lookup_fit("amd/model", Some(1)), Some(150_000));
        let text = std::fs::read_to_string(cache_path(FITS_FILE)).unwrap();
        let map: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(map["amd/model#1"]["tokens"], 150_000);
    }

    #[test]
    fn a_stale_memory_fit_is_forgotten() {
        let dir = TempDir::new("killi-learned-memory-fit-age");
        let _home = Home::set(dir.path());
        clear_process_fits();
        let now = now_secs();
        remember_fit_at("amd/model", None, 147_456, now - FIT_LIFETIME_SECS - 1);
        assert_eq!(lookup_fit_at("amd/model", None, now), None);
        clear_process_fits();
        remember_fit_at("amd/model", None, 147_456, now - 60);
        assert_eq!(lookup_fit_at("amd/model", None, now), Some(147_456));
    }
}
