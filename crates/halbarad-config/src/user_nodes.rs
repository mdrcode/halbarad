//! Top-level user configuration TOML nodes.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use halbarad_input::CompletionConfig;

use crate::config_node::{
    ConfigNode, bool_field, non_negative_count, non_negative_u64, parse_directory_override,
    positive_count, string_array, string_field,
};
use crate::runtime::NotificationWhen;
use crate::user::{
    DEFAULT_LINES_REPLAY_RESIZE, DEFAULT_LINES_TRANSCRIPT_MEMORY, DiagnosticsConfig, MudPreset,
    PlayLogsConfig,
};

pub(crate) struct ScriptsNode;

impl ConfigNode for ScriptsNode {
    type Value = Vec<PathBuf>;

    fn key() -> &'static str {
        "scripts"
    }

    fn default() -> Self::Value {
        Vec::new()
    }

    fn parse(value: &toml::Value, source_path: Option<&Path>) -> Result<Self::Value, String> {
        let mut scripts = value
            .as_array()
            .ok_or_else(|| "scripts must be an array".to_owned())?
            .iter()
            .map(|script| {
                script
                    .as_str()
                    .map(PathBuf::from)
                    .ok_or_else(|| "script paths must be strings".to_owned())
            })
            .collect::<Result<Vec<_>, _>>()?;
        if let Some(root) = source_path.and_then(Path::parent) {
            for script in &mut scripts {
                if script.is_relative() {
                    *script = root.join(&*script);
                }
            }
        }
        Ok(scripts)
    }
}

pub(crate) struct PresetsNode;

impl ConfigNode for PresetsNode {
    type Value = Vec<MudPreset>;

    fn key() -> &'static str {
        "preset"
    }

    fn default() -> Self::Value {
        Vec::new()
    }

    fn parse(value: &toml::Value, _source_path: Option<&Path>) -> Result<Self::Value, String> {
        let table = value
            .as_table()
            .ok_or_else(|| "preset must be a table".to_owned())?;
        let mut presets = Vec::with_capacity(table.len());
        for (name, value) in table {
            if name.trim().is_empty() {
                return Err("preset names must not be empty".to_owned());
            }
            let path = format!("preset.{name}");
            let table = value
                .as_table()
                .ok_or_else(|| format!("{path} must be a table"))?;
            let endpoint = table
                .get("endpoint")
                .ok_or_else(|| format!("{path}.endpoint is required"))?;
            let endpoint = string_field(endpoint, &format!("{path}.endpoint"))?;
            if endpoint.trim().is_empty() {
                return Err(format!("{path}.endpoint must not be empty"));
            }
            let packages = match table.get("packages") {
                Some(value) => string_array(value, &format!("{path}.packages"))?,
                None => Vec::new(),
            };
            let mut seen = HashSet::new();
            for package in &packages {
                if package.trim().is_empty() {
                    return Err(format!(
                        "{path}.packages must not contain empty package aliases"
                    ));
                }
                if !seen.insert(package.as_str()) {
                    return Err(format!(
                        "{path}.packages contains duplicate package: {package}"
                    ));
                }
            }
            presets.push(MudPreset {
                name: name.clone(),
                endpoint: endpoint.to_owned(),
                packages,
            });
        }
        Ok(presets)
    }
}

pub(crate) struct LinesTranscriptMemoryNode;

impl ConfigNode for LinesTranscriptMemoryNode {
    type Value = usize;

    fn key() -> &'static str {
        "lines_transcript_memory"
    }

    fn default() -> Self::Value {
        DEFAULT_LINES_TRANSCRIPT_MEMORY
    }

    fn parse(value: &toml::Value, _source_path: Option<&Path>) -> Result<Self::Value, String> {
        positive_count(value, "lines_transcript_memory")
    }
}

pub(crate) struct LinesReplayResizeNode;

impl ConfigNode for LinesReplayResizeNode {
    type Value = usize;

    fn key() -> &'static str {
        "lines_replay_resize"
    }

    fn default() -> Self::Value {
        DEFAULT_LINES_REPLAY_RESIZE
    }

    fn parse(value: &toml::Value, _source_path: Option<&Path>) -> Result<Self::Value, String> {
        non_negative_count(value, "lines_replay_resize")
    }
}

pub(crate) struct NotificationsNode;

impl ConfigNode for NotificationsNode {
    type Value = NotificationWhen;

    fn key() -> &'static str {
        "notifications"
    }

    fn default() -> Self::Value {
        NotificationWhen::default()
    }

    fn parse(value: &toml::Value, _source_path: Option<&Path>) -> Result<Self::Value, String> {
        let table = value
            .as_table()
            .ok_or_else(|| "notifications must be a table".to_owned())?;
        let Some(value) = table.get("when") else {
            return Ok(NotificationWhen::default());
        };
        match value
            .as_str()
            .ok_or_else(|| "notifications.when must be a string".to_owned())?
        {
            "never" => Ok(NotificationWhen::Never),
            "background" => Ok(NotificationWhen::Background),
            "always" => Ok(NotificationWhen::Always),
            other => Err(format!(
                "notifications.when must be never, background, or always; got {other}"
            )),
        }
    }
}

pub(crate) struct CompletionNode;

impl ConfigNode for CompletionNode {
    type Value = CompletionConfig;

    fn key() -> &'static str {
        "completion"
    }

    fn default() -> Self::Value {
        CompletionConfig::default()
    }

    fn parse(value: &toml::Value, _source_path: Option<&Path>) -> Result<Self::Value, String> {
        let table = value
            .as_table()
            .ok_or_else(|| "completion must be a table".to_owned())?;
        let mut completion = CompletionConfig::default();
        if let Some(value) = table.get("ghost") {
            completion.ghost = bool_field(value, "completion.ghost")?;
        }
        if let Some(value) = table.get("ghost_first_word_chars") {
            completion.ghost_first_word_chars =
                non_negative_count(value, "completion.ghost_first_word_chars")?;
        }
        if let Some(value) = table.get("ghost_nth_word_chars") {
            completion.ghost_nth_word_chars =
                non_negative_count(value, "completion.ghost_nth_word_chars")?;
        }
        if let Some(value) = table.get("carousel") {
            completion.carousel = bool_field(value, "completion.carousel")?;
        }
        if let Some(value) = table.get("carousel_chars") {
            completion.carousel_chars = non_negative_count(value, "completion.carousel_chars")?;
        }
        Ok(completion)
    }
}

pub(crate) struct DiagnosticsNode;

impl ConfigNode for DiagnosticsNode {
    type Value = DiagnosticsConfig;

    fn key() -> &'static str {
        "diagnostics"
    }

    fn default() -> Self::Value {
        DiagnosticsConfig::default()
    }

    fn parse(value: &toml::Value, source_path: Option<&Path>) -> Result<Self::Value, String> {
        let table = value
            .as_table()
            .ok_or_else(|| "diagnostics must be a table".to_owned())?;
        let mut diagnostics = DiagnosticsConfig::default();
        if let Some(value) = table.get("enabled") {
            diagnostics.enabled = bool_field(value, "diagnostics.enabled")?;
        }
        if let Some(value) = table.get("directory") {
            diagnostics.directory = Some(parse_directory_override(
                value,
                "diagnostics.directory",
                source_path,
            )?);
        }
        if let Some(value) = table.get("max_queue_events") {
            diagnostics.max_queue_events = positive_count(value, "diagnostics.max_queue_events")?;
        }
        if let Some(value) = table.get("retention_days") {
            diagnostics.retention_days = non_negative_u64(value, "diagnostics.retention_days")?;
        }
        if let Some(value) = table.get("retention_sessions") {
            diagnostics.retention_sessions =
                non_negative_count(value, "diagnostics.retention_sessions")?;
        }
        if let Some(value) = table.get("prune_on_startup") {
            diagnostics.prune_on_startup = bool_field(value, "diagnostics.prune_on_startup")?;
        }
        Ok(diagnostics)
    }
}

pub(crate) struct PlayLogsNode;

impl ConfigNode for PlayLogsNode {
    type Value = PlayLogsConfig;

    fn key() -> &'static str {
        "play_logs"
    }

    fn default() -> Self::Value {
        PlayLogsConfig::default()
    }

    fn parse(value: &toml::Value, source_path: Option<&Path>) -> Result<Self::Value, String> {
        let table = value
            .as_table()
            .ok_or_else(|| "play_logs must be a table".to_owned())?;
        let mut play_logs = PlayLogsConfig::default();
        if let Some(value) = table.get("enabled") {
            play_logs.enabled = bool_field(value, "play_logs.enabled")?;
        }
        if let Some(value) = table.get("directory") {
            play_logs.directory = Some(parse_directory_override(
                value,
                "play_logs.directory",
                source_path,
            )?);
        }
        if let Some(value) = table.get("flush_interval_seconds") {
            let seconds = non_negative_u64(value, "play_logs.flush_interval_seconds")?;
            if seconds == 0 {
                return Err("play_logs.flush_interval_seconds must be at least 1".to_owned());
            }
            play_logs.flush_interval_seconds = seconds;
        }
        Ok(play_logs)
    }
}
