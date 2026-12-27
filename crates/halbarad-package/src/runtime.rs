//! Package runtime state and slash-command execution against the script engine.

use halbarad_engine::EngineAction;

mod commands;
mod state;

pub use commands::{
    PackagePreparation, add_script_changes, apply, conflict_reason, execute, first_loaded_conflict,
    package_loaded_scripts, prepare,
};
pub use state::{
    LoadedScript, PackageLoadState, PackageRuntimeState, package_identity, script_identity,
};

pub fn lifecycle_notice(verb: &str, path: &str, banner: Option<&str>) -> EngineAction {
    let mut text = format!("{verb}: {path}");
    if let Some(banner) = banner.filter(|banner| !banner.is_empty()) {
        text.push_str(" [");
        text.push_str(banner);
        text.push(']');
    }
    EngineAction::Notice(text)
}
