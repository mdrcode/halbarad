//! Slash-command vocabulary and parsing.

mod command;
mod package;

pub use command::{COMMANDS, Command, CommandOwner, CommandSpec};
pub use package::{PackageCommand, PackageCommandParseError};
