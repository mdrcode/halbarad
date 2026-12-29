//! User-level and live runtime configuration types.

use std::path::PathBuf;

use halbarad_input::CompletionConfig;
use halbarad_shell::{NotificationWhen, ShellConfig};

const DEFAULT_TRANSCRIPT_LINES: usize = 10_000;
const DEFAULT_RESIZE_REPLAY_LINES: usize = 5_000;

/// User-level configuration loaded once at startup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserConfig {
    pub scripts: Vec<PathBuf>,
    pub script_root: Option<PathBuf>,
    /// Maximum retained logical transcript lines.
    pub transcript_lines: usize,
    /// Maximum newest logical transcript lines replayed after resize.
    pub resize_replay_lines: usize,
    /// Desktop-notification policy.
    pub notifications: NotificationWhen,
    /// Completion preview policy.
    pub completion: CompletionConfig,
}

impl Default for UserConfig {
    fn default() -> Self {
        Self {
            scripts: Vec::new(),
            script_root: None,
            transcript_lines: DEFAULT_TRANSCRIPT_LINES,
            resize_replay_lines: DEFAULT_RESIZE_REPLAY_LINES,
            notifications: NotificationWhen::default(),
            completion: CompletionConfig::default(),
        }
    }
}

/// Effective configuration used by the running application.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RuntimeConfig {
    shell: ShellConfig,
    gmcp_modules: Option<Vec<String>>,
}

impl RuntimeConfig {
    /// Seed runtime configuration from the user-level shell configuration.
    pub fn from_shell(shell: ShellConfig) -> Self {
        Self {
            shell,
            gmcp_modules: None,
        }
    }

    pub fn shell(&self) -> &ShellConfig {
        &self.shell
    }

    pub fn shell_mut(&mut self) -> &mut ShellConfig {
        &mut self.shell
    }

    pub fn gmcp_modules(&self) -> Option<&[String]> {
        self.gmcp_modules.as_deref()
    }

    pub fn set_gmcp_modules(&mut self, modules: Option<Vec<String>>) {
        self.gmcp_modules = modules;
    }
}
