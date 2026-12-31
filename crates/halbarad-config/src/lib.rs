//! User-level and live runtime configuration, platform paths, and storage helpers.
//!
//! This crate is the single owner of Halbarad configuration, environment-variable
//! and platform-directory resolution, SQLite storage targets, and private file
//! creation helpers.

mod config_node;
mod environment;
mod keymap;
mod path;
mod runtime;
mod runtime_nodes;
mod sqlite;
mod storage;
mod user;
mod user_nodes;

pub use config_node::ConfigNode;
pub use environment::HalbaradDirectories;
pub use keymap::{InputAction, KeyContext, Keymap, keybinding_help_lines};
pub use path::expand_tilde;
pub use runtime::{DockConfig, InputRow, NotificationWhen, RuntimeConfig, ShellBindings};
pub use runtime_nodes::RuntimeOverrides;
pub use sqlite::SqliteStorage;
pub use storage::{create_private_dir_all, create_private_file, open_private_append};
pub use user::{DiagnosticsConfig, MudPreset, PlayLogsConfig, UserConfig};
