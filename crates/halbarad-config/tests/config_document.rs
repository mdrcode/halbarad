use std::path::{Path, PathBuf};

use halbarad_config::{
    DiagnosticsConfig, HalbaradDirectories, NotificationWhen, PlayLogsConfig, RuntimeConfig,
    UserConfig,
};

fn parse_config(
    text: &str,
    source_path: Option<&Path>,
) -> Result<(UserConfig, RuntimeConfig), String> {
    let table: toml::Table = toml::from_str(text).map_err(|error| error.to_string())?;
    let user_config = UserConfig::from_toml(&table, source_path)?;
    let runtime_config = RuntimeConfig::from_toml(&table, source_path)?;
    Ok((user_config, runtime_config))
}

#[test]
fn parses_scripts_and_runtime_and_ignores_unknown_keys() {
    let (user, runtime) = parse_config(
        r#"
            scripts = ["scripts/shell_vars.luau"]
            endpoint = "localhost:4242"
            banner = "B ${endpoint}"
            future_key = true

            [future]
            ignored = true

            [shell_bindings]
            title = "${title}"
            future_binding = "x"

            [dock.content3]
            left = "${mume_char_status}"
            future_row_key = 1
        "#,
        None,
    )
    .unwrap();
    assert_eq!(user.scripts, [PathBuf::from("scripts/shell_vars.luau")]);
    assert_eq!(runtime.banner, "B ${endpoint}");
    assert_eq!(runtime.shell_bindings.title, "${title}");
    assert_eq!(runtime.dock.layout.rows[2].left, "${mume_char_status}");
}

#[test]
fn resolves_relative_scripts_against_config_file_parent() {
    let path = Path::new("/app/config.toml");
    let (user, runtime) = parse_config("scripts = [\"scripts/vars.luau\"]\n", Some(path)).unwrap();
    assert_eq!(user.scripts, [PathBuf::from("/app/scripts/vars.luau")]);
    assert_eq!(runtime, RuntimeConfig::default());
}

#[test]
fn parses_shell_appearance_keys() {
    let (_, runtime) = parse_config(
        r#"
            banner = "B ${endpoint}"

            [dock]
            order = ["content1", "input", "content2", "content3", "content4"]

            [dock.content1]
            fill = "-"
            left = "${prompt}"

            [dock.input]
            leader = "> "

            [keymap]
            "ctrl-l" = "toggle_help"

            [shell_bindings]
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
fn parses_mud_presets_into_user_config() {
    let (user, runtime) = parse_config(
        r#"
            [preset.mume]
            endpoint = "mume.org:4242"
            packages = ["mume", "extras"]

            [preset.other]
            endpoint = "other.example:4000"
        "#,
        None,
    )
    .unwrap();

    assert_eq!(user.presets.len(), 2);
    let mume = user.preset("mume").unwrap();
    assert_eq!(mume.name, "mume");
    assert_eq!(mume.endpoint, "mume.org:4242");
    assert_eq!(mume.packages, ["mume", "extras"]);
    assert_eq!(user.preset("Mume"), Some(mume));
    assert_eq!(user.preset("MUME"), Some(mume));
    let other = user.preset("other").unwrap();
    assert_eq!(other.endpoint, "other.example:4000");
    assert!(other.packages.is_empty());
    assert!(user.preset("missing").is_none());
    assert_eq!(runtime, RuntimeConfig::default());
}

#[test]
fn rejects_invalid_mud_presets() {
    for (text, expected) in [
        ("preset = true", "preset must be a table"),
        (
            "[preset.\"\"]\nendpoint = \"host:1\"",
            "preset names must not be empty",
        ),
        (
            "[preset.mume]\npackages = []",
            "preset.mume.endpoint is required",
        ),
        (
            "[preset.mume]\nendpoint = 1",
            "preset.mume.endpoint must be a string",
        ),
        (
            "[preset.mume]\nendpoint = \"  \"",
            "preset.mume.endpoint must not be empty",
        ),
        (
            "[preset.mume]\nendpoint = \"host:1\"\npackages = \"mume\"",
            "preset.mume.packages must be an array",
        ),
        (
            "[preset.mume]\nendpoint = \"host:1\"\npackages = [1]",
            "preset.mume.packages entries must be strings",
        ),
        (
            "[preset.mume]\nendpoint = \"host:1\"\npackages = [\"\"]",
            "preset.mume.packages must not contain empty package aliases",
        ),
        (
            "[preset.mume]\nendpoint = \"host:1\"\npackages = [\"mume\", \"mume\"]",
            "preset.mume.packages contains duplicate package: mume",
        ),
    ] {
        assert_eq!(parse_config(text, None), Err(expected.to_owned()), "{text}");
    }
}

#[test]
fn parses_transcript_and_replay_resize_limits_into_user_config() {
    let (user, runtime) = parse_config(
        "lines_transcript_memory = 5\nlines_replay_resize = 3\n",
        None,
    )
    .unwrap();
    assert_eq!(user.lines_transcript_memory, 5);
    assert_eq!(user.lines_replay_resize, 3);
    assert_eq!(runtime, RuntimeConfig::default());
}

#[test]
fn rejects_invalid_transcript_and_replay_resize_limits() {
    for (text, expected) in [
        (
            "lines_transcript_memory = -1",
            "lines_transcript_memory must be non-negative",
        ),
        (
            "lines_transcript_memory = 0",
            "lines_transcript_memory must be at least 1",
        ),
        (
            "lines_replay_resize = 1.5",
            "lines_replay_resize must be an integer",
        ),
        (
            "lines_replay_resize = \"5\"",
            "lines_replay_resize must be an integer",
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
            parse_config(&format!("[notifications]\nwhen = \"{text}\"\n"), None).unwrap();
        assert_eq!(user.notifications, expected);
        assert_eq!(runtime, RuntimeConfig::default());
    }
    let (user, _) = parse_config("[notifications]\n", None).unwrap();
    assert_eq!(user.notifications, NotificationWhen::Background);
}

#[test]
fn rejects_invalid_notification_policy() {
    assert_eq!(
        parse_config("[notifications]\nwhen = \"sometimes\"\n", None),
        Err("notifications.when must be never, background, or always; got sometimes".to_owned())
    );
    assert_eq!(
        parse_config("notifications = true\n", None),
        Err("notifications must be a table".to_owned())
    );
}

#[test]
fn parses_completion_settings_into_user_config() {
    let defaults = parse_config("compound_delimiter = \"|\"\n", None).unwrap();
    assert!(defaults.0.completion.ghost);
    assert_eq!(defaults.0.completion.ghost_first_word_chars, 2);
    assert_eq!(defaults.0.completion.ghost_nth_word_chars, 0);
    assert!(defaults.0.completion.carousel);
    assert_eq!(defaults.0.completion.carousel_chars, 5);
    assert_eq!(defaults.1.compound_delimiter, '|');

    let (user, runtime) = parse_config(
        "[completion]\nghost = false\nghost_first_word_chars = 0\nghost_nth_word_chars = 0\ncarousel = false\ncarousel_chars = 0\n",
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
            "[completion]\nghost = \"yes\"",
            "completion.ghost must be a boolean",
        ),
        (
            "[completion]\ncarousel = 1",
            "completion.carousel must be a boolean",
        ),
        (
            "[completion]\nghost_first_word_chars = -1",
            "completion.ghost_first_word_chars must be non-negative",
        ),
        (
            "[completion]\nghost_nth_word_chars = 1.5",
            "completion.ghost_nth_word_chars must be an integer",
        ),
        (
            "[completion]\ncarousel_chars = \"5\"",
            "completion.carousel_chars must be an integer",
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
    assert_eq!(user.play_logs.flush_interval_seconds, 5);
    assert_eq!(runtime, RuntimeConfig::default());

    let (user, _) = parse_config(
        "[play_logs]\nflush_interval_seconds = 7\n",
        Some(Path::new("/app/config.toml")),
    )
    .unwrap();
    assert_eq!(user.play_logs.flush_interval_seconds, 7);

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
        user.play_logs_dir(&HalbaradDirectories::from_env())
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
        disabled.play_logs_dir(&HalbaradDirectories::from_env()),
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
        (
            "[play_logs]\nflush_interval_seconds = 0",
            "play_logs.flush_interval_seconds must be at least 1",
        ),
        (
            "[play_logs]\nflush_interval_seconds = -1",
            "play_logs.flush_interval_seconds must be non-negative",
        ),
        (
            "[play_logs]\nflush_interval_seconds = \"5\"",
            "play_logs.flush_interval_seconds must be an integer",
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
    ] {
        assert_eq!(parse_config(text, None), Err(expected.to_owned()), "{text}");
    }
}

#[test]
fn empty_config_uses_defaults() {
    let (user, runtime) = parse_config("", None).unwrap();
    assert_eq!(runtime, RuntimeConfig::default());
    assert!(user.scripts.is_empty());
    assert!(user.presets.is_empty());
    assert_eq!(user.lines_transcript_memory, 100_000);
    assert_eq!(user.lines_replay_resize, 5_000);
    assert_eq!(user.notifications, NotificationWhen::Background);
    assert_eq!(user.completion, UserConfig::default().completion);
    assert_eq!(user.diagnostics, DiagnosticsConfig::default());
    assert_eq!(user.play_logs, PlayLogsConfig::default());
    assert!(user.play_logs.enabled);
    assert_eq!(user.play_logs.flush_interval_seconds, 5);
}
