//! User-level configuration loaded once at startup.

use std::path::{Path, PathBuf};

use halbarad_input::CompletionConfig;

use crate::config_node::ConfigNode;
use crate::environment::HalbaradDirectories;
use crate::runtime::NotificationWhen;
use crate::user_nodes::{
    CompletionNode, DiagnosticsNode, LinesReplayResizeNode, LinesTranscriptMemoryNode,
    NotificationsNode, PlayLogsNode, PresetsNode, ScriptsNode,
};

pub(crate) const DEFAULT_LINES_TRANSCRIPT_MEMORY: usize = 100_000;
pub(crate) const DEFAULT_LINES_REPLAY_RESIZE: usize = 5_000;
const DEFAULT_DIAGNOSTICS_MAX_QUEUE_EVENTS: usize = 100_000;
const DEFAULT_DIAGNOSTICS_RETENTION_DAYS: u64 = 30;
const DEFAULT_DIAGNOSTICS_RETENTION_SESSIONS: usize = 512;
pub(crate) const DEFAULT_PLAY_LOGS_FLUSH_INTERVAL_SECONDS: u64 = 5;

/// User-level diagnostics policy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiagnosticsConfig {
    /// Whether diagnostics writes (session journal and tracing log) are enabled.
    pub enabled: bool,
    /// Diagnostics directory override; `None` uses the platform cache directory.
    pub directory: Option<PathBuf>,
    pub max_queue_events: usize,
    pub retention_days: u64,
    pub retention_sessions: usize,
    pub prune_on_startup: bool,
}

impl Default for DiagnosticsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            directory: None,
            max_queue_events: DEFAULT_DIAGNOSTICS_MAX_QUEUE_EVENTS,
            retention_days: DEFAULT_DIAGNOSTICS_RETENTION_DAYS,
            retention_sessions: DEFAULT_DIAGNOSTICS_RETENTION_SESSIONS,
            prune_on_startup: true,
        }
    }
}

/// Named MUD startup target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MudPreset {
    pub name: String,
    pub endpoint: String,
    pub packages: Vec<String>,
}

/// User-level play logs policy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlayLogsConfig {
    /// Whether play logs are enabled.
    pub enabled: bool,
    /// Play logs directory override; `None` uses the platform Documents directory.
    pub directory: Option<PathBuf>,
    /// Maximum seconds between play log flushes.
    pub flush_interval_seconds: u64,
}

impl Default for PlayLogsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            directory: None,
            flush_interval_seconds: DEFAULT_PLAY_LOGS_FLUSH_INTERVAL_SECONDS,
        }
    }
}

/// User-level configuration loaded once at startup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserConfig {
    pub scripts: Vec<PathBuf>,
    /// Named MUD startup targets keyed by preset name in TOML.
    pub presets: Vec<MudPreset>,
    /// Maximum retained logical transcript lines.
    pub lines_transcript_memory: usize,
    /// Maximum newest logical transcript lines replayed after resize.
    pub lines_replay_resize: usize,
    /// Desktop-notification policy.
    pub notifications: NotificationWhen,
    /// Completion preview policy.
    pub completion: CompletionConfig,
    /// Diagnostics journaling and tracing policy.
    pub diagnostics: DiagnosticsConfig,
    /// Play logs storage policy.
    pub play_logs: PlayLogsConfig,
}

impl Default for UserConfig {
    fn default() -> Self {
        Self {
            scripts: Vec::new(),
            presets: Vec::new(),
            lines_transcript_memory: DEFAULT_LINES_TRANSCRIPT_MEMORY,
            lines_replay_resize: DEFAULT_LINES_REPLAY_RESIZE,
            notifications: NotificationWhen::default(),
            completion: CompletionConfig::default(),
            diagnostics: DiagnosticsConfig::default(),
            play_logs: PlayLogsConfig::default(),
        }
    }
}

impl UserConfig {
    /// Parse user-level nodes from a TOML document.
    pub fn from_toml(table: &toml::Table, source_path: Option<&Path>) -> Result<Self, String> {
        let mut config = Self::default();
        config.scripts = ScriptsNode::read(table, source_path)?;
        config.presets = PresetsNode::read(table, source_path)?;
        config.lines_transcript_memory = LinesTranscriptMemoryNode::read(table, source_path)?;
        config.lines_replay_resize = LinesReplayResizeNode::read(table, source_path)?;
        config.notifications = NotificationsNode::read(table, source_path)?;
        config.completion = CompletionNode::read(table, source_path)?;
        config.diagnostics = DiagnosticsNode::read(table, source_path)?;
        config.play_logs = PlayLogsNode::read(table, source_path)?;
        Ok(config)
    }

    /// Look up a MUD preset by name.
    pub fn preset(&self, name: &str) -> Option<&MudPreset> {
        self.presets
            .iter()
            .find(|preset| preset.name.eq_ignore_ascii_case(name))
    }

    /// Resolve the play logs directory from user config or platform defaults.
    pub fn play_logs_dir(&self, directories: &HalbaradDirectories) -> Option<PathBuf> {
        if !self.play_logs.enabled {
            return None;
        }
        self.play_logs
            .directory
            .clone()
            .or_else(|| directories.play_logs_dir().map(|path| path.to_path_buf()))
    }
}
