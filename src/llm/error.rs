use std::fmt;

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ErrorKind {
    #[default]
    Overflow,

    Auth,

    Quota,

    RateLimited,

    Media,

    Refused,

    Invalid,

    Transport,

    BadResponse,

    Other,
}

#[allow(dead_code)]
#[derive(Debug, Default)]
pub struct ProviderError {
    pub status: Option<u16>,

    pub wait: Option<Duration>,

    pub kind: ErrorKind,
    pub needs: Option<u64>,
    pub fits: Option<u64>,
    pub message: String,

    pub attempts: u32,

    pub(crate) advice: String,
}

impl fmt::Display for ProviderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} (after {} attempt(s)){}",
            self.message, self.attempts, self.advice
        )
    }
}

impl std::error::Error for ProviderError {}

pub(super) fn retryable_status(status: StatusCode) -> bool {
    matches!(status.as_u16(), 408 | 409 | 425 | 429 | 500..=599)
}

pub(crate) fn error_chain(error: &(dyn std::error::Error + 'static)) -> String {
    let mut chain = error.to_string();
    let mut source = error.source();
    while let Some(error) = source {
        chain.push_str(": ");
        chain.push_str(&error.to_string());
        source = error.source();
    }
    chain
}

pub(super) fn transport_failure(error: reqwest::Error, transport: u32) -> Failure {
    let chain = error_chain(&error);
    let fatal = error.is_builder() || chain.to_ascii_lowercase().contains("certificate");
    Failure {
        max_attempts: (!fatal && !error.is_timeout()).then_some(transport),
        ..Failure::of(
            ErrorKind::Transport,
            None,
            !fatal,
            format!("request failed: {chain}"),
        )
    }
}

pub(super) async fn body_excerpt(response: &mut reqwest::Response) -> String {
    let mut bytes = Vec::new();
    while bytes.len() < EXCERPT_BYTES {
        match response.chunk().await {
            Ok(Some(chunk)) => bytes.extend_from_slice(&chunk),
            Ok(None) | Err(_) => break,
        }
    }
    String::from_utf8_lossy(&bytes).trim().to_string()
}

pub(super) async fn body_text(response: &mut reqwest::Response) -> String {
    const MAX: usize = 8 * 1024 * 1024;
    let mut bytes = Vec::new();
    while bytes.len() < MAX {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                let take = (MAX - bytes.len()).min(chunk.len());
                bytes.extend_from_slice(&chunk[..take]);
                if chunk.len() > take {
                    break;
                }
            }
            Ok(None) | Err(_) => break,
        }
    }
    String::from_utf8_lossy(&bytes).trim().to_string()
}

pub(super) fn excerpt(body: &str) -> String {
    let mut text = String::with_capacity(body.len());
    let mut tag = false;
    for c in body.chars() {
        match c {
            '<' => tag = true,
            '>' => tag = false,
            _ if !tag => text.push(c),
            _ => {}
        }
    }
    truncate(&text.split_whitespace().collect::<Vec<_>>().join(" "), 500).to_string()
}

pub(super) const LONGEST_WAIT: Duration = Duration::from_secs(60);

const QUOTA_WORDS: [&str; 9] = [
    "usage limit",
    "quota",
    "budget_exceeded",
    "budget has been exceeded",
    "reset at",
    "exceeded your current",
    "usage_limit_exceeded",
    "用量上限",
    "使用上限",
];

const OVERFLOW_WORDS: [&str; 20] = [
    "context length",
    "context_length",
    "maximum context",
    "context window",
    "prompt is too long",
    "too many tokens",
    "input is too long",
    "context limit",
    "token limit",
    "maximum number of tokens",
    "exceeds the context",
    "request_too_large",
    "context_does_not_fit",
    "context_length_exceeded",
    "kv cache",
    "available context size",
    "configured limit",
    "tokens fit",
    "not enough free memory",
    "input tokens",
];

const UNKNOWN_MODEL_WORDS: [&str; 9] = [
    "not found",
    "not_found",
    "not exist",
    "unknown",
    "no such",
    "not supported",
    "unsupported",
    "not available",
    "invalid model",
];

const REFUSAL_WORDS: [&str; 4] = [
    "refusal",
    "content_filter",
    "content_policy",
    "content policy",
];

const BILLING_WORDS: [&str; 7] = [
    "credit balance",
    "insufficient credit",
    "insufficient balance",
    "insufficient_balance",
    "余额不足",
    "billing",
    "payment required",
];

const RATE_WORDS: [&str; 4] = ["rate limit", "rate_limit", "too many requests", "速率限制"];

const SERVER_CODES: [&str; 9] = [
    "server_error",
    "overloaded",
    "api_error",
    "timeout",
    "unavailable",
    "internal",
    "upstream",
    "gateway",
    "network",
];

const AUTH_CODES: [&str; 3] = ["authentication", "invalid_api_key", "permission"];

const QUOTA_CODES: [&str; 2] = ["usage_limit", "billing"];

const MEDIA_WORDS: [&str; 2] = ["image", "media"];

fn has_word(lower: &str, word: &str) -> bool {
    lower.match_indices(word).any(|(at, _)| {
        let before = lower[..at].chars().next_back();
        let after = lower[at + word.len()..].trim_start_matches('s');
        !before.is_some_and(char::is_alphabetic)
            && !after.chars().next().is_some_and(char::is_alphabetic)
    })
}

pub(super) fn spent_quota(text: &str) -> bool {
    let lower = text.to_lowercase();
    QUOTA_WORDS.iter().any(|w| lower.contains(w))
}

fn model_specific(lower: &str) -> bool {
    lower.contains("模型不存在")
        || lower.contains("invalid `signature` in `thinking` block")
        || (lower.contains("model") && UNKNOWN_MODEL_WORDS.iter().any(|w| lower.contains(w)))
}

fn out_of_credit(lower: &str) -> bool {
    BILLING_WORDS.iter().any(|w| lower.contains(w))
}

fn insufficient_quota(body: &str) -> bool {
    let Ok(value) = serde_json::from_str::<Value>(body) else {
        return false;
    };
    let error = value.get("error").unwrap_or(&value);
    error["code"] == "insufficient_quota" || error["type"] == "insufficient_quota"
}

pub(super) const QUOTA_RECHECK: Duration = Duration::from_secs(30);

pub(super) fn classify(status: StatusCode, retry_after: Option<Duration>, body: &str) -> Failure {
    let lower = body.to_lowercase();
    let named = retry_after
        .filter(|wait| !wait.is_zero())
        .or_else(|| body_wait(body));
    let quota = status == StatusCode::TOO_MANY_REQUESTS && spent_quota(body);
    let too_long = retry_after.is_some_and(|wait| wait > LONGEST_WAIT);
    let fit = crate::config::learned::parse_fit(body);
    let does_not_fit = fit.is_some() && OVERFLOW_WORDS.iter().any(|w| lower.contains(w));
    let kind = match status.as_u16() {
        429 if quota => ErrorKind::Quota,
        429 => ErrorKind::RateLimited,
        400 | 403 if out_of_credit(&lower) || insufficient_quota(body) => ErrorKind::Quota,
        401 | 403 => ErrorKind::Auth,
        402 => ErrorKind::Quota,
        400 | 413 | 422 if OVERFLOW_WORDS.iter().any(|w| lower.contains(w)) => ErrorKind::Overflow,
        400 | 415 if MEDIA_WORDS.iter().any(|w| has_word(&lower, w)) => ErrorKind::Media,
        400 | 422 if !model_specific(&lower) => ErrorKind::Invalid,
        _ if does_not_fit => ErrorKind::Overflow,
        _ => ErrorKind::Other,
    };
    Failure {
        kind,
        needs: fit.and_then(|f| f.needs),
        fits: fit.and_then(|f| f.fits),
        status: Some(status.as_u16()),
        retryable: retryable_status(status) && !too_long && kind != ErrorKind::Overflow,
        retry_after: if quota {
            Some(retry_after.unwrap_or(QUOTA_RECHECK))
        } else {
            retry_after
        },
        server_wait: named,
        max_attempts: quota.then_some(2),

        pre_stream: true,

        message: if body.starts_with('<') {
            format!("HTTP {status}: {}", excerpt(body))
        } else {
            format!("HTTP {status}: {}", truncate(body, 2000))
        },
    }
}

fn body_wait(body: &str) -> Option<Duration> {
    let number = |key: &str| {
        let quoted = format!("\"{key}\"");
        let at = body.find(&quoted)?;
        let rest = body[at + quoted.len()..].trim_start();
        let rest = rest.strip_prefix(':')?.trim_start();
        let end = rest
            .find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '+' | '-' | 'e' | 'E')))
            .unwrap_or(rest.len());
        rest[..end].parse::<f64>().ok()
    };
    for (key, unit) in [
        ("retry_after_ms", 1000.0),
        ("reset_after_ms", 1000.0),
        ("retry_after", 1.0),
        ("reset", 1.0),
        ("reset_after", 1.0),
    ] {
        if let Some(value) = number(key)
            && let Some(wait) = wait_from(value, unit)
        {
            return Some(wait);
        }
    }
    text_reset_wait(body)
}

fn text_reset_wait(body: &str) -> Option<Duration> {
    let lower = body.to_ascii_lowercase();
    let (start, len) = ["resets in ", "reset in "]
        .iter()
        .find_map(|word| lower.find(word).map(|at| (at, word.len())))?;
    let rest = &lower[start + len..];
    let mut secs: u64 = 0;
    let mut found = false;
    for word in rest.split(|c: char| !(c.is_ascii_digit() || c.is_ascii_alphabetic())) {
        let digits: String = word.chars().take_while(char::is_ascii_digit).collect();
        if digits.is_empty() {
            break;
        }
        let amount: u64 = digits.parse().ok()?;
        let unit = match &word[digits.len()..] {
            "d" => 86_400,
            "h" => 3_600,
            "m" => 60,
            "s" => 1,
            _ => break,
        };
        secs = secs.saturating_add(amount.saturating_mul(unit));
        found = true;
    }
    found.then(|| Duration::from_secs(secs))
}

fn wait_from(value: f64, unit: f64) -> Option<Duration> {
    const EPOCH_SECONDS: f64 = 1e9;
    const EPOCH_MILLIS: f64 = 1e12;
    let at = if value >= EPOCH_MILLIS {
        Some(value / 1000.0)
    } else if value >= EPOCH_SECONDS && unit == 1.0 {
        Some(value)
    } else {
        None
    };
    match at {
        Some(at) => {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .ok()?
                .as_secs_f64();
            Duration::try_from_secs_f64((at - now).max(0.0)).ok()
        }
        None => Duration::try_from_secs_f64(value / unit).ok(),
    }
}

pub(super) fn classify_stream_error(code: Option<&Value>, message: &str) -> Failure {
    classify_stream_status(None, code, message)
}

pub(super) fn classify_stream_status(
    status: Option<u16>,
    code: Option<&Value>,
    message: &str,
) -> Failure {
    let digits = |code: &str| !code.is_empty() && code.bytes().all(|b| b.is_ascii_digit());
    let numbered = code.and_then(|code| {
        code.as_u64().or_else(|| {
            code.as_str()
                .map(str::trim)
                .filter(|code| digits(code))
                .and_then(|code| code.parse().ok())
        })
    });
    let status = status
        .map(u64::from)
        .or(numbered)
        .and_then(|status| u16::try_from(status).ok())
        .filter(|status| (100..600).contains(status));
    let code = code
        .and_then(Value::as_str)
        .map(|code| code.trim().to_lowercase())
        .filter(|code| !digits(code))
        .unwrap_or_default();
    let lower = message.to_lowercase();
    let known = |words: &[&str]| words.iter().any(|w| code.contains(w));
    let said = |words: &[&str]| words.iter().any(|w| lower.contains(w));
    let recognised = known(&SERVER_CODES)
        || known(&["rate_limit", "invalid_request"])
        || known(&QUOTA_CODES)
        || spent_quota(&code)
        || known(&OVERFLOW_WORDS)
        || known(&REFUSAL_WORDS)
        || known(&AUTH_CODES);
    let heard = status.is_none() && !recognised;
    let server_side = known(&SERVER_CODES) || status.is_some_and(|status| status >= 500);
    let rate = known(&["rate_limit"]) || status == Some(429) || (heard && said(&RATE_WORDS));
    let fit = crate::config::learned::parse_fit(message);
    let does_not_fit = (known(&OVERFLOW_WORDS) || said(&OVERFLOW_WORDS)) && fit.is_some();
    let (kind, retryable) = if does_not_fit {
        (ErrorKind::Overflow, false)
    } else if known(&QUOTA_CODES)
        || spent_quota(&code)
        || status == Some(402)
        || ((heard || rate) && spent_quota(&lower))
        || (!server_side && !rate && out_of_credit(&lower))
    {
        (ErrorKind::Quota, false)
    } else if rate {
        (ErrorKind::RateLimited, true)
    } else if known(&OVERFLOW_WORDS)
        || (!server_side
            && status.is_none_or(|status| matches!(status, 400 | 413 | 422))
            && said(&OVERFLOW_WORDS))
    {
        (ErrorKind::Overflow, false)
    } else if known(&REFUSAL_WORDS) || (heard && said(&REFUSAL_WORDS)) {
        (ErrorKind::Refused, false)
    } else if known(&AUTH_CODES)
        || matches!(status, Some(401 | 403))
        || (heard && said(&["invalid api key", "invalid_api_key"]))
    {
        (ErrorKind::Auth, false)
    } else if known(&["invalid_request"]) || matches!(status, Some(400 | 422)) {
        match model_specific(&lower) {
            true => (ErrorKind::Other, false),
            false => (ErrorKind::Invalid, false),
        }
    } else if server_side {
        (ErrorKind::Other, true)
    } else if let Some(status) = status {
        (
            ErrorKind::Other,
            StatusCode::from_u16(status).is_ok_and(retryable_status),
        )
    } else {
        (ErrorKind::Other, code.is_empty())
    };
    Failure {
        needs: fit.and_then(|f| f.needs),
        fits: fit.and_then(|f| f.fits),
        ..Failure::of(kind, status, retryable, message.to_string())
    }
}

pub(super) fn backoff(attempt: u32) -> Duration {
    let base = (500u64 << (attempt - 1).min(6)).min(32_000);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    let jitter = base * u64::from(nanos % 26) / 100;
    Duration::from_millis(base + jitter)
}

#[cfg(test)]
mod wait_tests {
    use serde_json::json;

    use super::*;

    fn now() -> f64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs_f64()
    }

    #[test]
    fn a_reset_given_as_a_unix_time_is_the_time_until_then() {
        let in_a_minute = format!("{{\"error\":{{\"reset\":{}}}}}", (now() + 60.0) as u64);
        let wait = body_wait(&in_a_minute).unwrap();
        assert!(
            wait <= Duration::from_secs(61) && wait >= Duration::from_secs(55),
            "{wait:?}"
        );
        let millis = format!("{{\"reset\":{}}}", ((now() + 30.0) * 1000.0) as u64);
        let wait = body_wait(&millis).unwrap();
        assert!(
            wait <= Duration::from_secs(31) && wait >= Duration::from_secs(25),
            "{wait:?}"
        );
        let past = "{\"reset\":1000000000}";
        assert_eq!(body_wait(past), Some(Duration::ZERO));
        assert_eq!(
            body_wait("{\"retry_after\": 12}"),
            Some(Duration::from_secs(12))
        );
        assert_eq!(
            body_wait("{\"retry_after_ms\": 1500}"),
            Some(Duration::from_millis(1500))
        );
    }

    #[test]
    fn a_named_reset_wait_is_read_from_the_body() {
        let body = r#"{"error":{"type":"GoUsageLimitError","message":"usage limit reached (monthly, resets in 14d 23h)"}}"#;
        let failure = classify(StatusCode::TOO_MANY_REQUESTS, None, body);
        assert_eq!(failure.kind, ErrorKind::Quota);
        assert_eq!(
            failure.server_wait,
            Some(Duration::from_secs(14 * 86_400 + 23 * 3_600))
        );
        assert_eq!(failure.retry_after, Some(QUOTA_RECHECK));
        assert_eq!(
            body_wait("limit reached, reset in 2h 30m"),
            Some(Duration::from_secs(9000))
        );
    }

    #[test]
    fn a_body_reset_does_not_change_a_single_keys_quota_wait() {
        let body = "{\"error\":{\"message\":\"monthly quota exceeded\",\"retry_after\":7200}}";
        let failure = classify(StatusCode::TOO_MANY_REQUESTS, None, body);
        assert_eq!(failure.kind, ErrorKind::Quota);
        assert_eq!(failure.retry_after, Some(QUOTA_RECHECK));
        assert_eq!(failure.server_wait, Some(Duration::from_secs(7200)));
    }

    #[test]
    fn does_not_fit_is_never_a_server_retry() {
        let body = r#"{"error":{"type":"context_does_not_fit","code":"context_length_exceeded","message":"too big","needs":180000,"fits":161792}}"#;
        let failure = classify(StatusCode::BAD_REQUEST, None, body);
        assert_eq!(failure.kind, ErrorKind::Overflow);
        assert!(!failure.retryable);
        assert_eq!(failure.needs, Some(180_000));
        assert_eq!(failure.fits, Some(161_792));

        let body = "not enough free memory for the KV cache of this request: it needs 171650 tokens, 161792 tokens fit";
        let failure = classify(StatusCode::INTERNAL_SERVER_ERROR, None, body);
        assert_eq!(failure.kind, ErrorKind::Overflow);
        assert!(!failure.retryable);
        assert_eq!(failure.needs, Some(171_650));
        assert_eq!(failure.fits, Some(161_792));

        let failure = classify(
            StatusCode::SERVICE_UNAVAILABLE,
            None,
            "exceeds the available context size",
        );
        assert_eq!(failure.kind, ErrorKind::Overflow);
        assert!(!failure.retryable);

        let failure = classify(
            StatusCode::BAD_REQUEST,
            None,
            "Input tokens (210000) exceed the configured limit of 200000",
        );
        assert_eq!(failure.kind, ErrorKind::Overflow);
        assert_eq!(failure.needs, Some(210_000));
        assert_eq!(failure.fits, Some(200_000));

        let code = json!("context_length_exceeded");
        let failure = classify_stream_status(Some(400), Some(&code), "request too big");
        assert_eq!(failure.kind, ErrorKind::Overflow);
        assert!(!failure.retryable);
    }
}
