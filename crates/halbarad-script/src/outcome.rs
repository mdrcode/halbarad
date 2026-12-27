use std::path::PathBuf;

use halbarad_engine::EngineAction;

use crate::ScriptAction;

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
pub struct ScriptChange {
    pub old_path: Option<PathBuf>,
    pub new_path: Option<PathBuf>,
}

/// Outcome for one new or changed script in a batch.
#[derive(Debug, PartialEq, Eq)]
pub struct AppliedScript {
    pub path: PathBuf,
    pub outcome: ScriptLoadOutcome,
}

/// Outcome of a transactional script-set change.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ScriptChangeOutcome {
    /// New/changed scripts in change order.
    pub scripts: Vec<AppliedScript>,
    /// Actions emitted after the batch commits, such as GMCP supports updates.
    pub trailing_actions: Vec<EngineAction>,
}

pub(crate) fn map_action(action: ScriptAction) -> EngineAction {
    match action {
        ScriptAction::Print(text) => EngineAction::ScriptOutput(text),
        ScriptAction::SendInput(text) => EngineAction::SubmitInput(text),
        ScriptAction::SendGmcp(text) => EngineAction::SendGmcp(text),
        ScriptAction::Notify { title, body } => EngineAction::Notify { title, body },
        ScriptAction::Error(text) => EngineAction::Error(text),
        ScriptAction::ReplaceHints(hints) => EngineAction::ReplaceHints(hints),
        ScriptAction::SetCharacter(name) => EngineAction::SetCharacter(name),
        ScriptAction::ClearCharacter => EngineAction::ClearCharacter,
    }
}
