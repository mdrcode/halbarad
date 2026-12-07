/// The pure semantic state machine for the client.
///
/// No I/O, no async, no terminal access. Feed it connection/UI events and receive
/// actions for the shell to apply. It should be trivially testable.
pub trait MudEngine {
    type Event;
    type Action;

    /// Apply one event and return the actions it produced.
    fn apply(&mut self, event: Self::Event) -> Vec<Self::Action>;
}
