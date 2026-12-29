//! Shell prompt, status, banner, and layout configuration.

use halbarad_input::CompletionPreviewConfig;
use halbarad_text::display_width;
use halbarad_transcript::DEFAULT_TRANSCRIPT_MAX_LINES;
use halbarad_tui::{ContentRow, DEFAULT_RESIZE_REPLAY_LINES, DockLayout, DockOrder, DockSlot};

use crate::keymap::Keymap;

/// Variables supplied by the shell itself, never read from Lua.
pub(crate) const BUILTIN_VARIABLES: [&str; 5] =
    ["endpoint", "app_status", "mode", "prompt", "completion"];

/// Templates that bind shell variables to non-dock surfaces.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShellBindings {
    pub title: String,
}

impl ShellBindings {
    /// Extract bindings from an already-parsed config document.
    pub fn from_value(value: &toml::Value) -> Result<Self, String> {
        let Some(shell_value) = value.get("shell") else {
            return Ok(Self::default());
        };
        let shell = shell_value
            .as_table()
            .ok_or_else(|| "shell must be a table".to_owned())?;
        let Some(bindings_value) = shell.get("bindings") else {
            return Ok(Self::default());
        };
        let table = bindings_value
            .as_table()
            .ok_or_else(|| "shell.bindings must be a table".to_owned())?;
        let title = match table.get("title") {
            Some(value) => string_field(value, "shell.bindings.title")?.to_owned(),
            None => String::new(),
        };
        Ok(Self { title })
    }
}

/// When the shell is allowed to emit desktop notifications.
///
/// `Background` assumes focused until the terminal reports focus loss, so it
/// delivers nothing on terminals without focus reporting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NotificationWhen {
    Never,
    #[default]
    Background,
    Always,
}

/// Desktop-notification policy.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NotificationConfig {
    pub when: NotificationWhen,
}

/// Input-row leaders.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputRow {
    pub leader: String,
    pub secret_leader: String,
    /// Frames shown in place of `leader` while the server is not ready.
    pub busy_leader: Vec<String>,
}

impl Default for InputRow {
    fn default() -> Self {
        Self {
            leader: "\x1b[36m\u{276f}\x1b[0m ".to_owned(),
            secret_leader: "\x1b[35m\u{f023}\x1b[0m ".to_owned(),
            busy_leader: "○◎○"
                .chars()
                .map(|frame| format!("\x1b[36m{frame}\x1b[0m "))
                .collect(),
        }
    }
}

/// Text templates and shell surfaces for a shell instance.
///
/// Templates support `${endpoint}`, `${app_status}`, `${mode}`, `${prompt}`,
/// `${completion}`, and Lua shell variables.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShellConfig {
    /// Input-row leaders.
    pub input: InputRow,
    /// User bindings from shell variables to non-dock surfaces.
    pub bindings: ShellBindings,
    /// Live-dock layout.
    pub dock: DockLayout,
    /// Desktop-notification policy.
    pub notifications: NotificationConfig,
    /// Ordered live-dock sections below the stream/help area.
    pub dock_order: DockOrder,
    /// Delimiter used to split compound input; defaults to `;`.
    pub compound_delimiter: char,
    /// Maximum retained logical transcript lines before terminal-width wrapping.
    pub transcript_lines: usize,
    /// Maximum newest logical transcript lines replayed after a terminal resize.
    pub resize_replay_lines: usize,
    /// App-supplied command names offered as local completion candidates.
    pub completions: Vec<String>,
    /// Automatic completion preview policy.
    pub completion_preview: CompletionPreviewConfig,
    pub banner: String,
    /// App-supplied help pane lines.
    pub help: Vec<String>,
    pub keymap: Keymap,
}

impl Default for ShellConfig {
    fn default() -> Self {
        Self {
            input: InputRow::default(),
            bindings: ShellBindings::default(),
            dock: DockLayout::default(),
            notifications: NotificationConfig::default(),
            dock_order: DockOrder::default(),
            compound_delimiter: ';',
            transcript_lines: DEFAULT_TRANSCRIPT_MAX_LINES,
            resize_replay_lines: DEFAULT_RESIZE_REPLAY_LINES,
            completions: Vec::new(),
            completion_preview: CompletionPreviewConfig::default(),
            banner: "Halbarad shell\nConnection: ${endpoint}\nF1 help; Ctrl-C quits.".to_owned(),
            help: Vec::new(),
            keymap: Keymap::default(),
        }
    }
}

impl ShellConfig {
    /// Apply a `[shell]` table over the default configuration.
    pub fn from_value(value: &toml::Value) -> Result<Self, String> {
        let mut config = Self::default();
        let Some(shell_value) = value.get("shell") else {
            return Ok(config);
        };
        let shell = shell_value
            .as_table()
            .ok_or_else(|| "shell must be a table".to_owned())?;

        if let Some(value) = shell.get("compound_delimiter") {
            let delimiter = string_field(value, "shell.compound_delimiter")?;
            let mut chars = delimiter.chars();
            config.compound_delimiter = match (chars.next(), chars.next()) {
                (Some(delimiter), None) => delimiter,
                _ => return Err("shell.compound_delimiter must be one character".to_owned()),
            };
        }
        if let Some(value) = shell.get("completion_ghost") {
            config.completion_preview.ghost = bool_field(value, "shell.completion_ghost")?;
        }
        if let Some(value) = shell.get("completion_ghost_first_word_chars") {
            config.completion_preview.ghost_first_word_chars =
                non_negative_count(value, "shell.completion_ghost_first_word_chars")?;
        }
        if let Some(value) = shell.get("completion_ghost_nth_word_chars") {
            config.completion_preview.ghost_nth_word_chars =
                non_negative_count(value, "shell.completion_ghost_nth_word_chars")?;
        }
        if let Some(value) = shell.get("completion_carousel") {
            config.completion_preview.carousel = bool_field(value, "shell.completion_carousel")?;
        }
        if let Some(value) = shell.get("completion_carousel_chars") {
            config.completion_preview.carousel_chars =
                non_negative_count(value, "shell.completion_carousel_chars")?;
        }
        if let Some(value) = shell.get("transcript_lines") {
            config.transcript_lines = positive_count(value, "shell.transcript_lines")?;
        }
        if let Some(value) = shell.get("resize_replay_lines") {
            config.resize_replay_lines = non_negative_count(value, "shell.resize_replay_lines")?;
        }
        if let Some(value) = shell.get("banner") {
            config.banner = string_field(value, "shell.banner")?.to_owned();
        }
        if let Some(value) = shell.get("dock") {
            apply_dock(value, &mut config)?;
        }
        if let Some(value) = shell.get("notifications") {
            config.notifications = notification_config(value)?;
        }
        config.bindings = ShellBindings::from_value(value)?;
        config.keymap = Keymap::from_value(value)?;
        Ok(config)
    }

    pub(crate) fn variable_names(&self) -> Vec<String> {
        let mut names = Vec::new();
        let mut collect = |template: &str| {
            let mut rest = template;
            while let Some((_, name, next)) = next_binding(rest) {
                if !name.is_empty()
                    && !BUILTIN_VARIABLES.contains(&name)
                    && !names.iter().any(|existing| existing == name)
                {
                    names.push(name.to_owned());
                }
                rest = next;
            }
        };
        collect(&self.bindings.title);
        for row in &self.dock.rows {
            collect(&row.left);
            collect(&row.center);
            collect(&row.right);
        }
        collect(&self.input.leader);
        collect(&self.input.secret_leader);
        for frame in &self.input.busy_leader {
            collect(frame);
        }
        collect(&self.banner);
        names
    }
}

fn apply_dock(value: &toml::Value, config: &mut ShellConfig) -> Result<(), String> {
    let table = value
        .as_table()
        .ok_or_else(|| "shell.dock must be a table".to_owned())?;
    if let Some(value) = table.get("order") {
        config.dock_order = dock_order(value)?;
    }
    for (name, index) in [
        ("content1", 0),
        ("content2", 1),
        ("content3", 2),
        ("content4", 3),
    ] {
        if let Some(value) = table.get(name) {
            config.dock.rows[index] = content_row(
                value,
                config.dock.rows[index].clone(),
                &format!("shell.dock.{name}"),
            )?;
        }
    }
    if let Some(value) = table.get("input") {
        config.input = input_row(value, config.input.clone())?;
    }
    Ok(())
}

fn notification_config(value: &toml::Value) -> Result<NotificationConfig, String> {
    let table = value
        .as_table()
        .ok_or_else(|| "shell.notifications must be a table".to_owned())?;
    let mut config = NotificationConfig::default();
    if let Some(value) = table.get("when") {
        config.when = match string_field(value, "shell.notifications.when")? {
            "never" => NotificationWhen::Never,
            "background" => NotificationWhen::Background,
            "always" => NotificationWhen::Always,
            other => {
                return Err(format!(
                    "shell.notifications.when must be never, background, or always; got {other}"
                ));
            }
        };
    }
    Ok(config)
}

fn content_row(value: &toml::Value, mut row: ContentRow, name: &str) -> Result<ContentRow, String> {
    let table = value
        .as_table()
        .ok_or_else(|| format!("{name} must be a table"))?;
    if let Some(value) = table.get("fill") {
        let fill = string_field(value, &format!("{name}.fill"))?;
        if !fill.is_empty() {
            let mut chars = fill.chars();
            let character = chars.next().expect("non-empty fill");
            if chars.next().is_some() || display_width(&character.to_string()) != 1 {
                return Err(format!(
                    "{name}.fill must be empty or one single-cell character"
                ));
            }
        }
        row.fill = fill.to_owned();
    }
    if let Some(value) = table.get("base_style") {
        row.base_style = string_field(value, &format!("{name}.base_style"))?.to_owned();
    }
    if let Some(value) = table.get("left") {
        row.left = string_field(value, &format!("{name}.left"))?.to_owned();
    }
    if let Some(value) = table.get("center") {
        row.center = string_field(value, &format!("{name}.center"))?.to_owned();
    }
    if let Some(value) = table.get("right") {
        row.right = string_field(value, &format!("{name}.right"))?.to_owned();
    }
    if let Some(value) = table.get("hide_if_empty") {
        row.hide_if_empty = value
            .as_bool()
            .ok_or_else(|| format!("{name}.hide_if_empty must be a boolean"))?;
    }
    Ok(row)
}

fn input_row(value: &toml::Value, mut row: InputRow) -> Result<InputRow, String> {
    let table = value
        .as_table()
        .ok_or_else(|| "shell.dock.input must be a table".to_owned())?;
    if let Some(value) = table.get("leader") {
        row.leader = string_field(value, "shell.dock.input.leader")?.to_owned();
    }
    if let Some(value) = table.get("secret_leader") {
        row.secret_leader = string_field(value, "shell.dock.input.secret_leader")?.to_owned();
    }
    if let Some(value) = table.get("busy_leader") {
        row.busy_leader = string_array(value, "shell.dock.input.busy_leader")?;
    }
    Ok(row)
}

fn bool_field(value: &toml::Value, name: &str) -> Result<bool, String> {
    value
        .as_bool()
        .ok_or_else(|| format!("{name} must be a boolean"))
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

fn string_field<'a>(value: &'a toml::Value, name: &str) -> Result<&'a str, String> {
    value
        .as_str()
        .ok_or_else(|| format!("{name} must be a string"))
}

fn string_array(value: &toml::Value, name: &str) -> Result<Vec<String>, String> {
    value
        .as_array()
        .ok_or_else(|| format!("{name} must be an array"))?
        .iter()
        .map(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| format!("{name} entries must be strings"))
        })
        .collect()
}

fn dock_order(value: &toml::Value) -> Result<DockOrder, String> {
    let slots = string_array(value, "shell.dock.order")?
        .into_iter()
        .map(|name| match name.to_ascii_lowercase().as_str() {
            "content1" => Ok(DockSlot::Content1),
            "input" => Ok(DockSlot::Input),
            "content2" => Ok(DockSlot::Content2),
            "content3" => Ok(DockSlot::Content3),
            "content4" => Ok(DockSlot::Content4),
            other => Err(format!("unknown dock slot: {other}")),
        })
        .collect::<Result<Vec<_>, _>>()?;
    DockOrder::new(slots).map_err(|error| error.to_string())
}

/// Expand `${name}` placeholders in a shell template. Missing names expand empty.
pub(crate) fn expand_template(template: &str, variables: &[(&str, &str)]) -> String {
    let mut output = String::with_capacity(template.len());
    let mut rest = template;
    while let Some((prefix, name, next)) = next_binding(rest) {
        output.push_str(prefix);
        if let Some(value) = lookup(name, variables) {
            output.push_str(value);
        }
        rest = next;
    }
    output.push_str(rest);
    output
}

fn next_binding(rest: &str) -> Option<(&str, &str, &str)> {
    let start = rest.find("${")?;
    let after = &rest[start + 2..];
    let end = after.find('}')?;
    Some((&rest[..start], &after[..end], &after[end + 1..]))
}

fn lookup<'a>(name: &str, variables: &[(&str, &'a str)]) -> Option<&'a str> {
    variables
        .iter()
        .find(|(candidate, _)| *candidate == name)
        .map(|(_, value)| *value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_known_placeholders_and_drops_unknowns() {
        assert_eq!(
            expand_template(
                "${mode}: ${app_status} @ ${endpoint} ${unknown}",
                &[
                    ("mode", "line"),
                    ("app_status", "ready"),
                    ("endpoint", "host:1")
                ]
            ),
            "line: ready @ host:1 "
        );
        assert_eq!(
            expand_template("${known} ${unknown}", &[("known", "value")]),
            "value "
        );
        assert_eq!(
            expand_template(
                "${app_status}",
                &[("app_status", "builtin"), ("app_status", "script")]
            ),
            "builtin"
        );
    }

    #[test]
    fn config_collects_unique_variable_names_from_rows_and_bindings() {
        let mut config = ShellConfig::default();
        config.bindings.title = "${title} ${title}".to_owned();
        config.dock.rows[2].left = "${char_status} ${target}".to_owned();
        config.dock.rows[2].right = "${app_status}".to_owned();
        config.dock.rows[3].right = "${char_status}".to_owned();
        config.input.leader = "${leader}".to_owned();
        assert_eq!(
            config.variable_names(),
            ["title", "char_status", "target", "leader"]
        );
    }

    fn parse_bindings(text: &str) -> ShellBindings {
        let value: toml::Value = toml::from_str(text).unwrap();
        ShellBindings::from_value(&value).unwrap()
    }

    #[test]
    fn parses_title_binding_from_toml() {
        let bindings = parse_bindings(
            r#"
                [future]
                enabled = true

                [shell]
                theme = "default"

                [shell.bindings]
                title = "${title}"
            "#,
        );
        assert_eq!(bindings.title, "${title}");
    }

    #[test]
    fn missing_bindings_section_is_empty() {
        let bindings = parse_bindings("[future]\nenabled = true");
        assert_eq!(bindings, ShellBindings::default());
    }

    #[test]
    fn rejects_malformed_shell_sections() {
        for (text, expected) in [
            ("shell = \"nope\"", "shell must be a table"),
            (
                "[shell]\nbindings = \"nope\"",
                "shell.bindings must be a table",
            ),
            ("[shell]\nkeys = \"nope\"", "shell.keys must be a table"),
            (
                "[shell.bindings]\ntitle = 1",
                "shell.bindings.title must be a string",
            ),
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
            (
                "[shell]\ntranscript_lines = -1",
                "shell.transcript_lines must be non-negative",
            ),
            (
                "[shell]\ntranscript_lines = 0",
                "shell.transcript_lines must be at least 1",
            ),
            (
                "[shell]\nresize_replay_lines = 1.5",
                "shell.resize_replay_lines must be an integer",
            ),
            (
                "[shell]\nresize_replay_lines = \"5\"",
                "shell.resize_replay_lines must be an integer",
            ),
        ] {
            let value: toml::Value = toml::from_str(text).unwrap();
            assert_eq!(
                ShellConfig::from_value(&value),
                Err(expected.to_owned()),
                "{text}"
            );
        }
    }

    #[test]
    fn rejects_invalid_dock_fill() {
        for fill in ["界", "ab"] {
            let value: toml::Value =
                toml::from_str(&format!("[shell.dock.content1]\nfill = \"{fill}\"\n")).unwrap();
            assert_eq!(
                ShellConfig::from_value(&value),
                Err(
                    "shell.dock.content1.fill must be empty or one single-cell character"
                        .to_owned()
                )
            );
        }
    }

    #[test]
    fn parses_dock_rows_and_input_leaders() {
        let value: toml::Value = toml::from_str(
            r#"
                [shell.dock]
                order = ["content1", "input", "content2", "content3", "content4"]

                [shell.dock.content1]
                fill = ""
                base_style = "\u001b[2m"
                left = "${prompt}"
                right = "${completion}"
                hide_if_empty = true

                [shell.dock.content3]
                left = "${char_status}"
                right = "${app_status}"

                [shell.dock.content4]
                right = "${room_chars}"

                [shell.dock.input]
                leader = "> "
                secret_leader = "* "
                busy_leader = ["a", "b"]
            "#,
        )
        .unwrap();
        let config = ShellConfig::from_value(&value).unwrap();
        assert_eq!(config.dock_order.slots().len(), 5);
        assert_eq!(config.dock.rows[0].left, "${prompt}");
        assert_eq!(config.dock.rows[0].right, "${completion}");
        assert_eq!(config.dock.rows[0].base_style, "\u{1b}[2m");
        assert!(config.dock.rows[0].hide_if_empty);
        assert_eq!(config.dock.rows[2].left, "${char_status}");
        assert_eq!(config.dock.rows[2].right, "${app_status}");
        assert_eq!(config.dock.rows[3].right, "${room_chars}");
        assert_eq!(config.input.leader, "> ");
        assert_eq!(config.input.secret_leader, "* ");
        assert_eq!(config.input.busy_leader, ["a", "b"]);
    }

    #[test]
    fn rejects_unknown_dock_slots() {
        let value: toml::Value = toml::from_str(
            r#"
                [shell.dock]
                order = ["content1", "input", "status1"]
            "#,
        )
        .unwrap();
        assert_eq!(
            ShellConfig::from_value(&value),
            Err("unknown dock slot: status1".to_owned())
        );
    }

    #[test]
    fn parses_notification_when() {
        for (text, expected) in [
            ("never", NotificationWhen::Never),
            ("background", NotificationWhen::Background),
            ("always", NotificationWhen::Always),
        ] {
            let value: toml::Value =
                toml::from_str(&format!("[shell.notifications]\nwhen = \"{text}\"\n")).unwrap();
            assert_eq!(
                ShellConfig::from_value(&value).unwrap().notifications.when,
                expected
            );
        }
    }

    #[test]
    fn rejects_invalid_notification_when() {
        let value: toml::Value =
            toml::from_str("[shell.notifications]\nwhen = \"sometimes\"\n").unwrap();
        assert_eq!(
            ShellConfig::from_value(&value),
            Err(
                "shell.notifications.when must be never, background, or always; got sometimes"
                    .to_owned()
            )
        );
    }

    #[test]
    fn parses_shell_completion_settings_and_compound_delimiter() {
        let defaults: toml::Value =
            toml::from_str("[shell]\ncompound_delimiter = \"|\"\n").unwrap();
        let config = ShellConfig::from_value(&defaults).unwrap();
        assert_eq!(config.compound_delimiter, '|');
        assert!(config.completion_preview.ghost);
        assert_eq!(config.completion_preview.ghost_first_word_chars, 2);
        assert_eq!(config.completion_preview.ghost_nth_word_chars, 1);
        assert!(config.completion_preview.carousel);
        assert_eq!(config.completion_preview.carousel_chars, 5);

        let explicit: toml::Value = toml::from_str(
            "[shell]\ncompletion_ghost = false\ncompletion_ghost_first_word_chars = 0\ncompletion_ghost_nth_word_chars = 0\ncompletion_carousel = false\ncompletion_carousel_chars = 0\n",
        )
        .unwrap();
        let config = ShellConfig::from_value(&explicit).unwrap();
        assert!(!config.completion_preview.ghost);
        assert_eq!(config.completion_preview.ghost_first_word_chars, 0);
        assert_eq!(config.completion_preview.ghost_nth_word_chars, 0);
        assert!(!config.completion_preview.carousel);
        assert_eq!(config.completion_preview.carousel_chars, 0);
    }

    #[test]
    fn parses_transcript_and_resize_replay_limits() {
        let defaults = ShellConfig::default();
        assert_eq!(defaults.transcript_lines, DEFAULT_TRANSCRIPT_MAX_LINES);
        assert_eq!(defaults.resize_replay_lines, DEFAULT_RESIZE_REPLAY_LINES);

        let value: toml::Value =
            toml::from_str("[shell]\ntranscript_lines = 5\nresize_replay_lines = 3\n").unwrap();
        let config = ShellConfig::from_value(&value).unwrap();
        assert_eq!(config.transcript_lines, 5);
        assert_eq!(config.resize_replay_lines, 3);
    }

    #[test]
    fn default_config_has_content_rows_and_input_leaders() {
        let config = ShellConfig::default();
        assert_eq!(config.bindings, ShellBindings::default());
        assert_eq!(config.dock_order, DockOrder::default());
        assert_eq!(config.notifications.when, NotificationWhen::Background);
        assert!(config.dock.rows[0].left.contains("${prompt}"));
        assert!(config.dock.rows[0].right.contains("${completion}"));
        assert_eq!(config.dock.rows[1].fill, "─");
        assert!(config.dock.rows[2].right.contains("${app_status}"));
        assert!(config.input.leader.contains('\u{276f}'));
        assert!(config.banner.contains("${endpoint}"));
        assert!(config.completion_preview.ghost);
        assert_eq!(config.completion_preview.ghost_first_word_chars, 2);
        assert_eq!(config.completion_preview.ghost_nth_word_chars, 1);
        assert!(config.completion_preview.carousel);
        assert_eq!(config.completion_preview.carousel_chars, 5);
        assert!(config.completions.is_empty());
        assert!(config.help.is_empty());
        assert_eq!(config.transcript_lines, 10_000);
        assert_eq!(config.resize_replay_lines, 5_000);
    }
}
