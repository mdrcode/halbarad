use std::path::PathBuf;

use halbarad_engine::EngineAction;

/// Result of loading or reloading a script.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ScriptLoadOutcome {
    /// Whether the script was actually loaded.
    pub loaded: bool,
    /// Actions emitted directly while executing the script.
    pub actions: Vec<EngineAction>,
    /// Actions emitted by callbacks invoked immediately during load, such as
    /// `connection.on_connect` while already connected.
    pub callback_actions: Vec<EngineAction>,
    /// Single-line banner declared by the script, if any.
    pub banner: Option<String>,
}

/// One script-set change applied atomically with its sibling changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ScriptChange {
    pub(crate) old_path: Option<PathBuf>,
    pub(crate) new_path: Option<PathBuf>,
}
