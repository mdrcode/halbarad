//! User-level and live runtime configuration types.

use std::path::PathBuf;

use halbarad_shell::ShellConfig;

/// User-level configuration loaded once at startup.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UserConfig {
    pub scripts: Vec<PathBuf>,
    pub script_root: Option<PathBuf>,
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
