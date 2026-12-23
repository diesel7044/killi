mod browser;
mod fetch;
mod page_cache;
mod page_data;
mod page_doors;
mod page_read;
mod page_robots;
mod readable;
mod search;
pub(crate) mod setup;
#[cfg(target_os = "macos")]
pub(crate) mod webkit;

use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use dom_smoothie::{Config, Readability, TextMode};
use regex::Regex;
use serde_json::Value;
use tokio::process::Command;

use super::bash::{OwnSession, Tracked, track};
use super::{Context, Output, SearchSettings, files, max_bytes, spill, uint};
use crate::llm::truncate;

pub use fetch::fetch_url;
pub use search::web_search;
pub use setup::{CONTAINER, start_searxng};

use browser::{Temp, render, screenshot};
use readable::{decode, extract, html_title, plain};

#[cfg(test)]
use browser::Running;
#[cfg(test)]
use fetch::fetch_url_with;
#[cfg(test)]
use fetch::{fetch_error, raw_github, shown, shown_with};
#[cfg(test)]
use page_data::embedded;
#[cfg(test)]
use page_doors::door;
#[cfg(test)]
pub(super) use page_read::strip;
#[cfg(test)]
use readable::readable;
#[cfg(test)]
use search::{Source, brave_page, hits, keenable, retryable, search, search_chain, sources};

#[cfg(test)]
const MAX_DOWNLOAD: usize = 10 * 1024 * 1024;

fn max_download() -> usize {
    crate::limits::size(crate::limits::get().web_download_bytes)
}
const MIN_READABLE: usize = 200;

const USER_AGENT: &str = concat!(
    "Mozilla/5.0 (compatible; killi/",
    env!("CARGO_PKG_VERSION"),
    "; +https://github.com/timwuhaotian/killi)"
);
const ACCEPT: &str = "text/markdown, text/html;q=0.9, */*;q=0.5";

#[derive(Clone, Copy)]
pub(super) struct Manners {
    pub robots: bool,
    pub throttle: bool,
    pub cache: bool,
}

impl Manners {
    pub(super) fn polite() -> Self {
        Self {
            robots: true,
            throttle: true,
            cache: true,
        }
    }
    #[cfg(test)]
    pub(super) fn plain() -> Self {
        Self {
            robots: false,
            throttle: false,
            cache: false,
        }
    }
}

#[cfg(test)]
mod tests;
