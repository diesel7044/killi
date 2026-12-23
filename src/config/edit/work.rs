use std::path::Path;

use anyhow::Result;

use super::agent::set_table_lines;

pub fn set_work_folder(path: &Path, folder: Option<&str>) -> Result<()> {
    let line = folder.map(|folder| format!("folder = {}", toml::Value::String(folder.to_string())));
    set_table_lines(path, "work", &[("folder", line)])
}
