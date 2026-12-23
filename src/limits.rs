use std::sync::RwLock;
use std::time::Duration;

use serde::Deserialize;

pub const NO_LIMIT_SECS: u64 = 100 * 365 * 24 * 60 * 60;
pub const NO_LIMIT_SIZE: usize = 1 << 50;
pub const NO_LIMIT_BYTES: u64 = 1 << 50;
pub const NO_LIMIT_COUNT: usize = 1 << 20;

pub const NO_LIMIT_DURATION: Duration = Duration::from_secs(NO_LIMIT_SECS);

#[derive(Debug, Default, Clone, Copy, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Limits {
    pub bash_timeout: Option<u64>,
    pub bash_max_timeout: Option<u64>,
    pub bash_capture_bytes: Option<usize>,
    pub bash_finished_keep_bytes: Option<usize>,

    pub tool_output_lines: Option<usize>,
    pub tool_output_bytes: Option<usize>,
    pub tool_line_chars: Option<usize>,
    pub read_max_bytes: Option<u64>,

    pub search_matches: Option<usize>,
    pub search_max_files: Option<usize>,
    pub search_max_file_bytes: Option<u64>,
    pub search_scan_files: Option<usize>,
    pub search_scan_bytes: Option<u64>,

    pub web_download_bytes: Option<usize>,
    pub web_browser_timeout: Option<u64>,
    pub web_pdf_timeout: Option<u64>,
    pub web_search_results: Option<usize>,
    pub web_search_max_results: Option<usize>,
    pub image_download_bytes: Option<usize>,

    pub llm_attempts: Option<u32>,
    pub llm_transport_attempts: Option<u32>,
    pub llm_max_wait: Option<u64>,
    pub llm_connect_timeout: Option<u64>,
    pub llm_read_timeout: Option<u64>,

    pub mcp_timeout: Option<u64>,
    pub mcp_eager_timeout: Option<u64>,
    pub broker_line_bytes: Option<usize>,

    pub agent_group_parallel: Option<usize>,
    pub background_agents: Option<usize>,
    pub swarm_max_items: Option<usize>,
    pub compact_percent: Option<u64>,

    pub memory_items: Option<usize>,
    pub memory_bytes: Option<usize>,
    pub memory_entry_chars: Option<usize>,
    pub memory_learned: Option<usize>,

    pub hook_output_bytes: Option<usize>,
    pub hook_model_text_bytes: Option<usize>,

    pub fullscreen_entries: Option<usize>,
    pub mention_files: Option<usize>,

    pub snapshot_max_files: Option<usize>,
    pub snapshot_big_file_bytes: Option<u64>,
    pub snapshot_git_timeout: Option<u64>,

    pub peer_task_max_timeout: Option<u64>,
    pub peer_task_timeout: Option<u64>,
    pub peer_ask_timeout: Option<u64>,
}

static LIMITS: RwLock<Option<Limits>> = RwLock::new(None);
static CONTEXT_WINDOW: RwLock<Option<u64>> = RwLock::new(None);

pub fn set(limits: Limits) {
    if let Ok(mut slot) = LIMITS.write() {
        *slot = Some(limits);
    }
}

pub fn get() -> Limits {
    LIMITS
        .read()
        .ok()
        .and_then(|slot| *slot)
        .unwrap_or_default()
}

pub fn set_context_window(tokens: Option<u64>) {
    if let Ok(mut slot) = CONTEXT_WINDOW.write() {
        *slot = tokens;
    }
}

fn context_window() -> Option<u64> {
    CONTEXT_WINDOW.read().ok().and_then(|slot| *slot)
}

pub fn pick<T: Copy + PartialOrd + Default>(value: Option<T>, default: T) -> T {
    value.filter(|v| *v > T::default()).unwrap_or(default)
}

pub fn size(value: Option<usize>) -> usize {
    value.filter(|&v| v > 0).unwrap_or(NO_LIMIT_SIZE)
}

pub fn size_u64(value: Option<u64>) -> u64 {
    value.filter(|&v| v > 0).unwrap_or(NO_LIMIT_BYTES)
}

pub fn count(value: Option<usize>) -> usize {
    value.filter(|&v| v > 0).unwrap_or(NO_LIMIT_COUNT)
}

pub fn secs_value(value: Option<u64>) -> u64 {
    value.filter(|&v| v > 0).unwrap_or(NO_LIMIT_SECS)
}

pub fn secs_opt(value: Option<u64>) -> Option<Duration> {
    value.filter(|&v| v > 0).map(Duration::from_secs)
}

pub fn secs(value: Option<u64>) -> Duration {
    secs_opt(value).unwrap_or(NO_LIMIT_DURATION)
}

pub fn tool_output_bytes(window: Option<u64>) -> usize {
    let tokens = window.unwrap_or(crate::config::DEFAULT_COMPACT_AT);
    usize::try_from(tokens).unwrap_or(usize::MAX)
}

pub fn output_bytes() -> usize {
    pick(get().tool_output_bytes, tool_output_bytes(context_window()))
}

pub fn swarm_max_items() -> usize {
    pick(get().swarm_max_items, 128)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unset_and_zero_mean_no_limit() {
        assert_eq!(size(None), NO_LIMIT_SIZE);
        assert_eq!(size(Some(0)), NO_LIMIT_SIZE);
        assert_eq!(size(Some(4096)), 4096);
        assert_eq!(size_u64(None), NO_LIMIT_BYTES);
        assert_eq!(size_u64(Some(0)), NO_LIMIT_BYTES);
        assert_eq!(size_u64(Some(10)), 10);
        assert_eq!(count(None), NO_LIMIT_COUNT);
        assert_eq!(count(Some(0)), NO_LIMIT_COUNT);
        assert_eq!(count(Some(7)), 7);
        assert_eq!(secs(None), NO_LIMIT_DURATION);
        assert_eq!(secs(Some(0)), NO_LIMIT_DURATION);
        assert_eq!(secs(Some(7)), Duration::from_secs(7));
        assert_eq!(secs_opt(None), None);
        assert_eq!(secs_opt(Some(0)), None);
    }

    #[test]
    fn swarm_max_items_default_and_any_positive() {
        set(Limits::default());
        assert_eq!(swarm_max_items(), 128);
        set(Limits {
            swarm_max_items: Some(0),
            ..Limits::default()
        });
        assert_eq!(swarm_max_items(), 128);
        set(Limits {
            swarm_max_items: Some(200),
            ..Limits::default()
        });
        assert_eq!(swarm_max_items(), 200);
        set(Limits {
            swarm_max_items: Some(1000),
            ..Limits::default()
        });
        assert_eq!(swarm_max_items(), 1000);
        set(Limits {
            swarm_max_items: Some(5000),
            ..Limits::default()
        });
        assert_eq!(swarm_max_items(), 5000);
        set(Limits::default());
    }

    #[test]
    fn a_tool_result_takes_a_quarter_of_the_window_in_bytes() {
        assert_eq!(tool_output_bytes(Some(204800)), 204800);
        assert_eq!(tool_output_bytes(None), 256000);
        assert_eq!(tool_output_bytes(Some(1_000_000)), 1_000_000);
    }

    #[test]
    fn reads_the_table() {
        let limits: Limits = toml::from_str(
            "bash_timeout = 120\nmemory_items = 40\ntool_line_chars = 4000\nbroker_line_bytes = 16777216\npeer_task_max_timeout = 43200\n",
        )
        .unwrap();
        assert_eq!(limits.bash_timeout, Some(120));
        assert_eq!(limits.memory_items, Some(40));
        assert_eq!(limits.tool_line_chars, Some(4000));
        assert_eq!(limits.broker_line_bytes, Some(16777216));
        assert_eq!(limits.peer_task_max_timeout, Some(43200));
        assert_eq!(limits.llm_attempts, None);
    }

    #[test]
    fn a_misspelt_key_is_an_error() {
        assert!(toml::from_str::<Limits>("bash_timout = 120\n").is_err());
    }

    #[test]
    fn the_example_file_lists_every_key() {
        let example = include_str!("../docs/limits-example.toml");
        let lines: Vec<&str> = example
            .lines()
            .filter_map(|line| line.strip_prefix("# "))
            .filter(|line| line.contains(" = "))
            .collect();
        assert_eq!(lines.len(), 45, "{example}");
        let mut table = String::new();
        for line in lines {
            table.push_str(line);
            table.push('\n');
        }
        let parsed: Limits = toml::from_str(&table).unwrap();
        let shown = format!("{parsed:?}");
        assert_eq!(shown.matches("Some(").count(), 45, "{shown}");
    }
}
