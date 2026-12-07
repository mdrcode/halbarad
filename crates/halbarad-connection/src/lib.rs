//! Connection ports and adapters for Halbarad.
//!
//! The crate owns the shell-facing `MudConnection` seam, the plain TCP adapter,
//! and the Telnet adapter plus its protocol implementation under [`telnet`].

pub mod events;
pub mod tcp;
pub mod telnet;
pub mod traits;

pub use events::{ConnectionEvent, Prompt, PromptLine};
pub use tcp::TcpConnection;
pub use telnet::TelnetConnection;
pub use traits::{MudConnection, TerminalSize};
