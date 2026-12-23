mod agent;
mod delegation;
mod models;
mod provider;
mod routes;
mod text;
mod ui;
mod work;

#[cfg(test)]
mod tests;

#[cfg(test)]
use super::*;

pub use agent::{set_mode, set_plan_mode, set_swarm_parallel, set_verbosity};
pub use models::{
    has_setting, has_setting_in, remove_models, set_advisor_model, set_agent_number,
    set_backup_model, set_compaction_number, set_model_bool, set_model_effort, set_model_level,
    set_model_number,
};
#[cfg(test)]
pub(crate) use provider::editable_keys;
pub(crate) use provider::{EditableKey, KeyEdit, apply_key_edit};
pub use provider::{add_provider_key, remove_provider_key, remove_provider_key_at};
pub use routes::{remove_route, set_model_public_only, set_route, valid_name as valid_route_name};
pub use ui::{set_image, set_search, set_ui_theme};
pub use work::set_work_folder;

pub(super) use models::set_default_model;
pub(crate) use models::with_model_field;
pub(super) use provider::{KEY_FIELDS, with_provider_fields};
