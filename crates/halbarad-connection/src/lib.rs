//! Connection ports and adapters for Halbarad.
//!
//! The crate owns the shell-facing `MudConnection` seam and the Telnet adapter
//! plus its protocol implementation under [`telnet`].

pub mod events;
pub mod telnet;
pub mod traits;

pub use events::{ConnectionEvent, Prompt, PromptLine};
pub use telnet::TelnetConnection;
pub use traits::{MudConnection, TerminalSize};
