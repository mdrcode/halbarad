//! Parsed application config document.

use std::path::{Path, PathBuf};

use halbarad_config::{NotificationWhen, RuntimeConfig, UserConfig};

/// Parse a TOML config document directly into user and runtime config levels.
///
/// Relative script paths are resolved against the config file's parent
/// directory when `source_path` is provided.
pub fn parse_config(
    text: &str,
    source_path: Option<&Path>,
) -> Result<(UserConfig, RuntimeConfig), String> {
    let value: toml::Value = toml::from_str(text).map_err(|error| error.to_string())?;
    let mut scripts = match value.get("scripts") {
        Some(value) => value
            .as_array()
            .ok_or_else(|| "scripts must be an array".to_owned())?
            .iter()
            .map(|script| {
                script
                    .as_str()
                    .map(PathBuf::from)
                    .ok_or_else(|| "script paths must be strings".to_owned())
            })
            .collect::<Result<Vec<_>, _>>()?,
        None => Vec::new(),
    };
    let script_root = source_path.and_then(Path::parent).map(Path::to_path_buf);
    if let Some(root) = &script_root {
        for script in &mut scripts {
            if script.is_relative() {
                *script = root.join(&*script);
            }
        }
    }
    let mut user_config = UserConfig {
        scripts,
        script_root,
        ..UserConfig::default()
    };
    if let Some(diagnostics) = value.get("diagnostics") {
        let diagnostics = diagnostics
            .as_table()
            .ok_or_else(|| "diagnostics must be a table".to_owned())?;
        if let Some(value) = diagnostics.get("enabled") {
            user_config.diagnostics.enabled = bool_field(value, "diagnostics.enabled")?;
        }
        if let Some(value) = diagnostics.get("directory") {
            user_config.diagnostics.directory = Some(parse_directory_override(
                value,
                "diagnostics.directory",
                source_path,
            )?);
        }
        if let Some(value) = diagnostics.get("max_queue_events") {
            user_config.diagnostics.max_queue_events =
                positive_count(value, "diagnostics.max_queue_events")?;
        }
        if let Some(value) = diagnostics.get("retention_days") {
            user_config.diagnostics.retention_days =
                non_negative_u64(value, "diagnostics.retention_days")?;
        }
        if let Some(value) = diagnostics.get("retention_sessions") {
            user_config.diagnostics.retention_sessions =
                non_negative_count(value, "diagnostics.retention_sessions")?;
        }
        if let Some(value) = diagnostics.get("prune_on_startup") {
            user_config.diagnostics.prune_on_startup =
                bool_field(value, "diagnostics.prune_on_startup")?;
        }
        if let Some(value) = diagnostics.get("log_filter") {
            user_config.diagnostics.log_filter =
                string_field(value, "diagnostics.log_filter")?.to_owned();
        }
    }
    if let Some(play_logs) = value.get("play_logs") {
        let play_logs = play_logs
            .as_table()
            .ok_or_else(|| "play_logs must be a table".to_owned())?;
        if let Some(value) = play_logs.get("enabled") {
            user_config.play_logs.enabled = bool_field(value, "play_logs.enabled")?;
        }
        if let Some(value) = play_logs.get("directory") {
            user_config.play_logs.directory = Some(parse_directory_override(
                value,
                "play_logs.directory",
                source_path,
            )?);
        }
    }
    if let Some(shell) = value.get("shell") {
        let shell = shell
            .as_table()
            .ok_or_else(|| "shell must be a table".to_owned())?;
        if let Some(value) = shell.get("lines_transcript_memory") {
            user_config.lines_transcript_memory =
                positive_count(value, "shell.lines_transcript_memory")?;
        }
        if let Some(value) = shell.get("lines_resize_replay") {
            user_config.lines_resize_replay =
                non_negative_count(value, "shell.lines_resize_replay")?;
        }
        if let Some(value) = shell.get("notifications") {
            user_config.notifications = parse_notification_when(value)?;
        }
        if let Some(value) = shell.get("completion_ghost") {
            user_config.completion.ghost = bool_field(value, "shell.completion_ghost")?;
        }
        if let Some(value) = shell.get("completion_ghost_first_word_chars") {
            user_config.completion.ghost_first_word_chars =
                non_negative_count(value, "shell.completion_ghost_first_word_chars")?;
        }
        if let Some(value) = shell.get("completion_ghost_nth_word_chars") {
            user_config.completion.ghost_nth_word_chars =
                non_negative_count(value, "shell.completion_ghost_nth_word_chars")?;
        }
        if let Some(value) = shell.get("completion_carousel") {
            user_config.completion.carousel = bool_field(value, "shell.completion_carousel")?;
        }
        if let Some(value) = shell.get("completion_carousel_chars") {
            user_config.completion.carousel_chars =
                non_negative_count(value, "shell.completion_carousel_chars")?;
        }
    }
    let runtime_config = RuntimeConfig::from_value(&value)?;

    Ok((user_config, runtime_config))
}

fn parse_directory_override(
    value: &toml::Value,
    name: &str,
    source_path: Option<&Path>,
) -> Result<PathBuf, String> {
    let directory = string_field(value, name)?;
    if directory.trim().is_empty() {
        return Err(format!("{name} must not be empty"));
    }
    let directory = PathBuf::from(directory);
    if directory.is_relative() {
        let root = source_path
            .and_then(Path::parent)
            .ok_or_else(|| format!("{name} must be absolute when no config path is available"))?;
        Ok(root.join(directory))
    } else {
        Ok(directory)
    }
}

fn bool_field(value: &toml::Value, name: &str) -> Result<bool, String> {
    value
        .as_bool()
        .ok_or_else(|| format!("{name} must be a boolean"))
}

fn non_negative_u64(value: &toml::Value, name: &str) -> Result<u64, String> {
    let count = value
        .as_integer()
        .ok_or_else(|| format!("{name} must be an integer"))?;
    u64::try_from(count).map_err(|_| format!("{name} must be non-negative"))
}

fn string_field<'a>(value: &'a toml::Value, name: &str) -> Result<&'a str, String> {
    value
        .as_str()
        .ok_or_else(|| format!("{name} must be a string"))
}

fn non_negative_count(value: &toml::Value, name: &str) -> Result<usize, String> {
    let count = value
        .as_integer()
        .ok_or_else(|| format!("{name} must be an integer"))?;
    usize::try_from(count).map_err(|_| format!("{name} must be non-negative"))
}

fn positive_count(value: &toml::Value, name: &str) -> Result<usize, String> {
    let count = non_negative_count(value, name)?;
    if count == 0 {
        return Err(format!("{name} must be at least 1"));
    }
    Ok(count)
}

fn parse_notification_when(value: &toml::Value) -> Result<NotificationWhen, String> {
    let table = value
        .as_table()
        .ok_or_else(|| "shell.notifications must be a table".to_owned())?;
    let Some(value) = table.get("when") else {
        return Ok(NotificationWhen::default());
    };
    match value
        .as_str()
        .ok_or_else(|| "shell.notifications.when must be a string".to_owned())?
    {
        "never" => Ok(NotificationWhen::Never),
        "background" => Ok(NotificationWhen::Background),
        "always" => Ok(NotificationWhen::Always),
        other => Err(format!(
            "shell.notifications.when must be never, background, or always; got {other}"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn parses_scripts_and_shell_and_ignores_unknown_keys() {
        let (user, runtime) = parse_config(
            r#"
                scripts = ["scripts/shell_vars.luau"]
                endpoint = "localhost:4242"

                [future]
                ignored = true

                [shell]
                banner = "B ${endpoint}"
                future_shell_key = true

                [shell.bindings]
                title = "${title}"
                future_binding = "x"

                [shell.dock.content3]
                left = "${mume_char_status}"
                future_row_key = 1
            "#,
            None,
        )
        .unwrap();
        assert_eq!(user.scripts, [PathBuf::from("scripts/shell_vars.luau")]);
        assert!(user.script_root.is_none());
        assert_eq!(runtime.banner, "B ${endpoint}");
        assert_eq!(runtime.shell_bindings.title, "${title}");
        assert_eq!(runtime.dock.layout.rows[2].left, "${mume_char_status}");
        assert!(runtime.gmcp_modules.is_none());
    }

    #[test]
    fn resolves_relative_scripts_against_config_file_parent() {
        let path = Path::new("/app/config.toml");
        let (user, runtime) =
            parse_config("scripts = [\"scripts/vars.luau\"]\n", Some(path)).unwrap();
        assert_eq!(user.scripts, [PathBuf::from("/app/scripts/vars.luau")]);
        assert_eq!(user.script_root.as_deref(), Some(Path::new("/app")));
        assert_eq!(runtime, RuntimeConfig::default());
    }

    #[test]
    fn parses_shell_appearance_keys() {
        let (_, runtime) = parse_config(
            r#"
                [shell]
                banner = "B ${endpoint}"

                [shell.dock]
                order = ["content1", "input", "content2", "content3", "content4"]

                [shell.dock.content1]
                fill = "-"
                left = "${prompt}"

                [shell.dock.input]
                leader = "> "

                [shell.keys]
                "ctrl-l" = "toggle_help"

                [shell.bindings]
                title = "${title}"
            "#,
            None,
        )
        .unwrap();
        assert_eq!(runtime.dock.input.leader, "> ");
        assert_eq!(runtime.banner, "B ${endpoint}");
        assert!(runtime.help.is_empty());
        assert!(runtime.completions.is_empty());
        assert_eq!(runtime.dock.layout.rows[0].fill, "-");
        assert_eq!(runtime.dock.layout.rows[0].left, "${prompt}");
        assert_eq!(runtime.dock.order.slots().len(), 5);
        assert_eq!(runtime.shell_bindings.title, "${title}");
    }

    #[test]
    fn parses_transcript_and_resize_replay_limits_into_user_config() {
        let (user, runtime) = parse_config(
            "[shell]\nlines_transcript_memory = 5\nlines_resize_replay = 3\n",
            None,
        )
        .unwrap();
        assert_eq!(user.lines_transcript_memory, 5);
        assert_eq!(user.lines_resize_replay, 3);
        assert_eq!(runtime, RuntimeConfig::default());
    }

    #[test]
    fn rejects_invalid_transcript_and_resize_replay_limits() {
        for (text, expected) in [
            (
                "[shell]\nlines_transcript_memory = -1",
                "shell.lines_transcript_memory must be non-negative",
            ),
            (
                "[shell]\nlines_transcript_memory = 0",
                "shell.lines_transcript_memory must be at least 1",
            ),
            (
                "[shell]\nlines_resize_replay = 1.5",
                "shell.lines_resize_replay must be an integer",
            ),
            (
                "[shell]\nlines_resize_replay = \"5\"",
                "shell.lines_resize_replay must be an integer",
            ),
        ] {
            assert_eq!(parse_config(text, None), Err(expected.to_owned()), "{text}");
        }
    }

    #[test]
    fn parses_notification_policy_into_user_config() {
        for (text, expected) in [
            ("never", NotificationWhen::Never),
            ("background", NotificationWhen::Background),
            ("always", NotificationWhen::Always),
        ] {
            let (user, runtime) =
                parse_config(&format!("[shell.notifications]\nwhen = \"{text}\"\n"), None).unwrap();
            assert_eq!(user.notifications, expected);
            assert_eq!(runtime, RuntimeConfig::default());
        }
        let (user, _) = parse_config("[shell.notifications]\n", None).unwrap();
        assert_eq!(user.notifications, NotificationWhen::Background);
    }

    #[test]
    fn rejects_invalid_notification_policy() {
        assert_eq!(
            parse_config("[shell.notifications]\nwhen = \"sometimes\"\n", None),
            Err(
                "shell.notifications.when must be never, background, or always; got sometimes"
                    .to_owned()
            )
        );
        assert_eq!(
            parse_config("[shell]\nnotifications = true\n", None),
            Err("shell.notifications must be a table".to_owned())
        );
    }

    #[test]
    fn parses_completion_settings_into_user_config() {
        let defaults = parse_config("[shell]\ncompound_delimiter = \"|\"\n", None).unwrap();
        assert!(defaults.0.completion.ghost);
        assert_eq!(defaults.0.completion.ghost_first_word_chars, 2);
        assert_eq!(defaults.0.completion.ghost_nth_word_chars, 1);
        assert!(defaults.0.completion.carousel);
        assert_eq!(defaults.0.completion.carousel_chars, 5);
        assert_eq!(defaults.1.compound_delimiter, '|');

        let (user, runtime) = parse_config(
            "[shell]\ncompletion_ghost = false\ncompletion_ghost_first_word_chars = 0\ncompletion_ghost_nth_word_chars = 0\ncompletion_carousel = false\ncompletion_carousel_chars = 0\n",
            None,
        )
        .unwrap();
        assert!(!user.completion.ghost);
        assert_eq!(user.completion.ghost_first_word_chars, 0);
        assert_eq!(user.completion.ghost_nth_word_chars, 0);
        assert!(!user.completion.carousel);
        assert_eq!(user.completion.carousel_chars, 0);
        assert_eq!(runtime, RuntimeConfig::default());
    }

    #[test]
    fn rejects_invalid_completion_settings() {
        for (text, expected) in [
            (
                "[shell]\ncompletion_ghost = \"yes\"",
                "shell.completion_ghost must be a boolean",
            ),
            (
                "[shell]\ncompletion_carousel = 1",
                "shell.completion_carousel must be a boolean",
            ),
            (
                "[shell]\ncompletion_ghost_first_word_chars = -1",
                "shell.completion_ghost_first_word_chars must be non-negative",
            ),
            (
                "[shell]\ncompletion_ghost_nth_word_chars = 1.5",
                "shell.completion_ghost_nth_word_chars must be an integer",
            ),
            (
                "[shell]\ncompletion_carousel_chars = \"5\"",
                "shell.completion_carousel_chars must be an integer",
            ),
        ] {
            assert_eq!(parse_config(text, None), Err(expected.to_owned()), "{text}");
        }
    }

    #[test]
    fn parses_diagnostics_config_into_user_config() {
        let (user, runtime) = parse_config(
            r#"
                [diagnostics]
                enabled = false
                directory = "logs/diagnostics"
                max_queue_events = 25
                retention_days = 7
                retention_sessions = 10
                prune_on_startup = false
                log_filter = "halbarad_shell=info"
            "#,
            Some(Path::new("/app/config.toml")),
        )
        .unwrap();
        assert!(!user.diagnostics.enabled);
        assert_eq!(
            user.diagnostics.directory.as_deref(),
            Some(Path::new("/app/logs/diagnostics"))
        );
        assert_eq!(user.diagnostics.max_queue_events, 25);
        assert_eq!(user.diagnostics.retention_days, 7);
        assert_eq!(user.diagnostics.retention_sessions, 10);
        assert!(!user.diagnostics.prune_on_startup);
        assert_eq!(user.diagnostics.log_filter, "halbarad_shell=info");
        assert_eq!(runtime, RuntimeConfig::default());
    }

    #[test]
    fn parses_play_logs_directory_into_user_config() {
        let (user, runtime) = parse_config(
            "[play_logs]\ndirectory = \"logs/play\"\n",
            Some(Path::new("/app/config.toml")),
        )
        .unwrap();
        assert_eq!(
            user.play_logs.directory.as_deref(),
            Some(Path::new("/app/logs/play"))
        );
        assert_eq!(runtime, RuntimeConfig::default());

        let (user, _) = parse_config(
            "[play_logs]\ndirectory = \"/var/log/halbarad/play\"\n",
            None,
        )
        .unwrap();
        assert_eq!(
            user.play_logs.directory.as_deref(),
            Some(Path::new("/var/log/halbarad/play"))
        );
        assert_eq!(
            user.play_logs_dir(&halbarad_config::HalbaradDirectories::from_env())
                .as_deref(),
            Some(Path::new("/var/log/halbarad/play"))
        );

        let (disabled, _) = parse_config(
            "[play_logs]\nenabled = false\ndirectory = \"/var/log/halbarad/play\"\n",
            None,
        )
        .unwrap();
        assert!(!disabled.play_logs.enabled);
        assert_eq!(
            disabled.play_logs_dir(&halbarad_config::HalbaradDirectories::from_env()),
            None
        );
    }

    #[test]
    fn rejects_invalid_play_logs_settings() {
        for (text, expected) in [
            ("play_logs = true", "play_logs must be a table"),
            (
                "[play_logs]\nenabled = \"yes\"",
                "play_logs.enabled must be a boolean",
            ),
            (
                "[play_logs]\ndirectory = 1",
                "play_logs.directory must be a string",
            ),
            (
                "[play_logs]\ndirectory = \"\"",
                "play_logs.directory must not be empty",
            ),
            (
                "[play_logs]\ndirectory = \"relative\"",
                "play_logs.directory must be absolute when no config path is available",
            ),
        ] {
            assert_eq!(parse_config(text, None), Err(expected.to_owned()), "{text}");
        }
    }

    #[test]
    fn rejects_invalid_diagnostics_settings() {
        for (text, expected) in [
            ("diagnostics = true", "diagnostics must be a table"),
            (
                "[diagnostics]\nenabled = \"yes\"",
                "diagnostics.enabled must be a boolean",
            ),
            (
                "[diagnostics]\ndirectory = 1",
                "diagnostics.directory must be a string",
            ),
            (
                "[diagnostics]\ndirectory = \"\"",
                "diagnostics.directory must not be empty",
            ),
            (
                "[diagnostics]\ndirectory = \"relative\"",
                "diagnostics.directory must be absolute when no config path is available",
            ),
            (
                "[diagnostics]\nmax_queue_events = 0",
                "diagnostics.max_queue_events must be at least 1",
            ),
            (
                "[diagnostics]\nretention_days = -1",
                "diagnostics.retention_days must be non-negative",
            ),
            (
                "[diagnostics]\nretention_sessions = \"many\"",
                "diagnostics.retention_sessions must be an integer",
            ),
            (
                "[diagnostics]\nprune_on_startup = 1",
                "diagnostics.prune_on_startup must be a boolean",
            ),
            (
                "[diagnostics]\nlog_filter = true",
                "diagnostics.log_filter must be a string",
            ),
        ] {
            assert_eq!(parse_config(text, None), Err(expected.to_owned()), "{text}");
        }
    }

    #[test]
    fn empty_config_uses_defaults() {
        let (user, runtime) = parse_config("", None).unwrap();
        assert_eq!(runtime, RuntimeConfig::default());
        assert!(user.scripts.is_empty());
        assert!(user.script_root.is_none());
        assert_eq!(user.lines_transcript_memory, 10_000);
        assert_eq!(user.lines_resize_replay, 5_000);
        assert_eq!(user.notifications, NotificationWhen::Background);
        assert_eq!(user.completion, UserConfig::default().completion);
        assert_eq!(
            user.diagnostics,
            halbarad_config::DiagnosticsConfig::default()
        );
        assert_eq!(user.play_logs, halbarad_config::PlayLogsConfig::default());
        assert!(user.play_logs.enabled);
    }
}
