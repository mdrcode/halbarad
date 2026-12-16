use std::collections::BTreeMap;

use crate::{EngineAction, EngineEvent};

/// Synchronous event/action port for the shell.
///
/// This abstracts over engine implementations, not transports. No I/O, no async,
/// no terminal access.
pub trait MudEngine {
    /// Apply one event and return the actions it produced.
    fn apply(&mut self, event: EngineEvent) -> Vec<EngineAction>;

    /// Clear transport-scoped state while keeping the engine lifetime.
    fn reset_connection(&mut self) {}

    /// Read the requested shell variables from the engine.
    ///
    /// Engines without script variables return an empty map.
    fn shell_vars(&self, names: &[String]) -> BTreeMap<String, String> {
        let _ = names;
        BTreeMap::new()
    }
}
