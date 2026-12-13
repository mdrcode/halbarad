use std::collections::BTreeMap;

/// Synchronous event/action port for the shell.
///
/// This abstracts over engine implementations, not transports. No I/O, no async,
/// no terminal access. Implementations may consume Telnet-shaped events;
/// `SessionEngine` deliberately does. A second transport should introduce
/// neutral event types or a shared vocabulary crate rather than widening this
/// trait speculatively.
pub trait MudEngine {
    type Event;
    type Action;

    /// Apply one event and return the actions it produced.
    fn apply(&mut self, event: Self::Event) -> Vec<Self::Action>;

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
