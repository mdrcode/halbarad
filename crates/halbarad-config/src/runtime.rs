//! Effective runtime configuration and shell presentation types.

use std::path::Path;

use halbarad_text::display_width;
use halbarad_tui::{ContentRow, DockLayout, DockOrder, DockSlot};

use crate::config_node::{ConfigNode, string_array, string_field};
use crate::keymap::Keymap;
use crate::runtime_nodes::{
    BannerNode, CompoundDelimiterNode, DockNode, KeymapNode, ShellBindingsNode,
};

pub(crate) const DEFAULT_BANNER: &str =
    "Halbarad shell\nConnection: ${endpoint}\nF1 help; Ctrl-C quits.";

/// Templates that bind shell variables to non-dock surfaces.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShellBindings {
    pub title: String,
}

impl ShellBindings {
    pub(crate) fn merge_value(&mut self, value: &toml::Value) -> Result<(), String> {
        let table = value
            .as_table()
            .ok_or_else(|| "shell_bindings must be a table".to_owned())?;
        if let Some(value) = table.get("title") {
            self.title = string_field(value, "shell_bindings.title")?.to_owned();
        }
        Ok(())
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

/// Live-dock configuration: content layout, slot order, and input leaders.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DockConfig {
    /// Input-row leaders.
    pub input: InputRow,
    /// Live-dock layout.
    pub layout: DockLayout,
    /// Ordered live-dock sections below the stream/help area.
    pub order: DockOrder,
}

/// Text templates and shell surfaces for a shell instance.
///
/// Templates support `${endpoint}`, `${app_status}`, `${mode}`, `${prompt}`,
/// `${completion}`, and Lua shell variables.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeConfig {
    /// User bindings from shell variables to non-dock surfaces.
    pub shell_bindings: ShellBindings,
    /// Live-dock configuration.
    pub dock: DockConfig,
    /// Delimiter used to split compound input; defaults to `;`.
    pub compound_delimiter: char,
    /// App-supplied command names offered as local completion candidates.
    pub completions: Vec<String>,
    pub banner: String,
    /// App-supplied help pane lines.
    pub help: Vec<String>,
    pub keymap: Keymap,
    pub gmcp_modules: Option<Vec<String>>,
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            shell_bindings: ShellBindings::default(),
            dock: DockConfig::default(),
            compound_delimiter: ';',
            completions: Vec::new(),
            banner: DEFAULT_BANNER.to_owned(),
            help: Vec::new(),
            keymap: Keymap::default(),
            gmcp_modules: None,
        }
    }
}

impl RuntimeConfig {
    /// Parse runtime-level nodes from a TOML document.
    pub fn from_toml(table: &toml::Table, source_path: Option<&Path>) -> Result<Self, String> {
        let mut config = Self::default();
        config.shell_bindings = ShellBindingsNode::read(table, source_path)?;
        config.dock = DockNode::read(table, source_path)?;
        config.compound_delimiter = CompoundDelimiterNode::read(table, source_path)?;
        config.banner = BannerNode::read(table, source_path)?;
        config.keymap = KeymapNode::read(table, source_path)?;
        Ok(config)
    }

    /// Merge present runtime nodes from a top-level table into this config.
    ///
    /// Absent nodes preserve their current values. Each node chooses whether
    /// merging replaces the whole value (`banner`, `compound_delimiter`) or
    /// merges specified fields/entries (`dock`, `shell_bindings`, `keymap`). On
    /// error this config is left unchanged.
    pub fn merge(&mut self, table: &toml::Table) -> Result<(), String> {
        let mut merged = self.clone();
        CompoundDelimiterNode::merge_table(table, &mut merged.compound_delimiter, None)?;
        BannerNode::merge_table(table, &mut merged.banner, None)?;
        DockNode::merge_table(table, &mut merged.dock, None)?;
        ShellBindingsNode::merge_table(table, &mut merged.shell_bindings, None)?;
        KeymapNode::merge_table(table, &mut merged.keymap, None)?;
        *self = merged;
        Ok(())
    }
}

impl DockConfig {
    pub(crate) fn merge_value(&mut self, value: &toml::Value) -> Result<(), String> {
        let table = value
            .as_table()
            .ok_or_else(|| "dock must be a table".to_owned())?;
        if let Some(value) = table.get("order") {
            self.order = dock_order(value)?;
        }
        for (name, index) in [
            ("content1", 0),
            ("content2", 1),
            ("content3", 2),
            ("content4", 3),
        ] {
            if let Some(value) = table.get(name) {
                self.layout.rows[index] = content_row(
                    value,
                    self.layout.rows[index].clone(),
                    &format!("dock.{name}"),
                )?;
            }
        }
        if let Some(value) = table.get("input") {
            self.input = input_row(value, self.input.clone())?;
        }
        Ok(())
    }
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
        .ok_or_else(|| "dock.input must be a table".to_owned())?;
    if let Some(value) = table.get("leader") {
        row.leader = string_field(value, "dock.input.leader")?.to_owned();
    }
    if let Some(value) = table.get("secret_leader") {
        row.secret_leader = string_field(value, "dock.input.secret_leader")?.to_owned();
    }
    if let Some(value) = table.get("busy_leader") {
        row.busy_leader = string_array(value, "dock.input.busy_leader")?;
    }
    Ok(row)
}

fn dock_order(value: &toml::Value) -> Result<DockOrder, String> {
    let slots = string_array(value, "dock.order")?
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

#[cfg(test)]
mod tests {
    use super::*;

    use halbarad_tui::{KeyCode, KeyModifiers};

    use crate::keymap::{InputAction, KeyContext};

    fn parse_runtime(value: &toml::Value) -> Result<RuntimeConfig, String> {
        RuntimeConfig::from_toml(
            value
                .as_table()
                .ok_or_else(|| "config document must be a table".to_owned())?,
            None,
        )
    }

    fn parse_bindings(text: &str) -> ShellBindings {
        let value: toml::Value = toml::from_str(text).unwrap();
        parse_runtime(&value).unwrap().shell_bindings
    }

    #[test]
    fn parses_title_binding_from_toml() {
        let bindings = parse_bindings(
            r#"
                [future]
                enabled = true

                [shell_bindings]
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
            ("banner = 1", "banner must be a string"),
            ("dock = \"nope\"", "dock must be a table"),
            (
                "shell_bindings = \"nope\"",
                "shell_bindings must be a table",
            ),
            ("keymap = \"nope\"", "keymap must be a table"),
            (
                "[shell_bindings]\ntitle = 1",
                "shell_bindings.title must be a string",
            ),
            (
                "compound_delimiter = \"::\"",
                "compound_delimiter must be one character",
            ),
        ] {
            let value: toml::Value = toml::from_str(text).unwrap();
            assert_eq!(parse_runtime(&value), Err(expected.to_owned()), "{text}");
        }
    }

    #[test]
    fn rejects_invalid_dock_fill() {
        for fill in ["界", "ab"] {
            let value: toml::Value =
                toml::from_str(&format!("[dock.content1]\nfill = \"{fill}\"\n")).unwrap();
            assert_eq!(
                parse_runtime(&value),
                Err("dock.content1.fill must be empty or one single-cell character".to_owned())
            );
        }
    }

    #[test]
    fn parses_dock_rows_and_input_leaders() {
        let value: toml::Value = toml::from_str(
            r#"
                [dock]
                order = ["content1", "input", "content2", "content3", "content4"]

                [dock.content1]
                fill = ""
                base_style = "\u001b[2m"
                left = "${prompt}"
                right = "${completion}"
                hide_if_empty = true

                [dock.content3]
                left = "${char_status}"
                right = "${app_status}"

                [dock.content4]
                right = "${room_chars}"

                [dock.input]
                leader = "> "
                secret_leader = "* "
                busy_leader = ["a", "b"]
            "#,
        )
        .unwrap();
        let config = parse_runtime(&value).unwrap();
        assert_eq!(config.dock.order.slots().len(), 5);
        assert_eq!(config.dock.layout.rows[0].left, "${prompt}");
        assert_eq!(config.dock.layout.rows[0].right, "${completion}");
        assert_eq!(config.dock.layout.rows[0].base_style, "\u{1b}[2m");
        assert!(config.dock.layout.rows[0].hide_if_empty);
        assert_eq!(config.dock.layout.rows[2].left, "${char_status}");
        assert_eq!(config.dock.layout.rows[2].right, "${app_status}");
        assert_eq!(config.dock.layout.rows[3].right, "${room_chars}");
        assert_eq!(config.dock.input.leader, "> ");
        assert_eq!(config.dock.input.secret_leader, "* ");
        assert_eq!(config.dock.input.busy_leader, ["a", "b"]);
    }

    #[test]
    fn rejects_unknown_dock_slots() {
        let value: toml::Value = toml::from_str(
            r#"
                [dock]
                order = ["content1", "input", "status1"]
            "#,
        )
        .unwrap();
        assert_eq!(
            parse_runtime(&value),
            Err("unknown dock slot: status1".to_owned())
        );
    }

    #[test]
    fn parses_compound_delimiter() {
        let value: toml::Value = toml::from_str("compound_delimiter = \"|\"\n").unwrap();
        let config = parse_runtime(&value).unwrap();
        assert_eq!(config.compound_delimiter, '|');
    }

    #[test]
    fn default_config_has_content_rows_and_input_leaders() {
        let config = RuntimeConfig::default();
        assert_eq!(config.shell_bindings, ShellBindings::default());
        assert_eq!(config.dock.order, DockOrder::default());
        assert!(config.dock.layout.rows[0].left.contains("${prompt}"));
        assert!(config.dock.layout.rows[0].right.contains("${completion}"));
        assert_eq!(config.dock.layout.rows[1].fill, "─");
        assert!(config.dock.layout.rows[2].right.contains("${app_status}"));
        assert!(config.dock.input.leader.contains('\u{276f}'));
        assert!(config.banner.contains("${endpoint}"));
        assert!(config.completions.is_empty());
        assert!(config.help.is_empty());
    }

    #[test]
    fn merge_overwrites_only_specified_fields() {
        let mut config = RuntimeConfig::default();
        config.banner = "user".to_owned();
        config.dock.layout.rows[2].left = "user-left".to_owned();
        config.dock.layout.rows[2].right = "user-right".to_owned();
        config.shell_bindings.title = "user-title".to_owned();
        let user_keymap: toml::Value = toml::from_str("[keymap]\n\"ctrl-l\" = \"quit\"\n").unwrap();
        config.keymap = Keymap::from_value(&user_keymap).unwrap();

        let value: toml::Value = toml::from_str(
            r#"
                banner = "package"

                [dock.content3]
                left = "package-left"

                [dock.content4]
                right = "package-right"

                [keymap]
                "ctrl-k" = "toggle_help"
            "#,
        )
        .unwrap();
        config.merge(value.as_table().unwrap()).unwrap();

        assert_eq!(config.banner, "package");
        assert_eq!(config.dock.layout.rows[2].left, "package-left");
        assert_eq!(config.dock.layout.rows[2].right, "user-right");
        assert_eq!(config.dock.layout.rows[3].right, "package-right");
        assert_eq!(config.shell_bindings.title, "user-title");
        let context = KeyContext {
            secret: false,
            help_open: false,
        };
        assert_eq!(
            config
                .keymap
                .input_action(KeyCode::Char('l'), KeyModifiers::CONTROL, context),
            Some(InputAction::Quit)
        );
        assert_eq!(
            config
                .keymap
                .input_action(KeyCode::Char('k'), KeyModifiers::CONTROL, context),
            Some(InputAction::ToggleHelp)
        );
    }

    #[test]
    fn merge_is_atomic_on_error() {
        let mut config = RuntimeConfig::default();
        config.banner = "user".to_owned();
        config.dock.layout.rows[2].left = "user-left".to_owned();
        let original = config.clone();
        let value: toml::Value = toml::from_str(
            r#"
                banner = "package"

                [dock.content3]
                left = "package-left"

                [dock.content4]
                fill = "界"
            "#,
        )
        .unwrap();

        assert_eq!(
            config.merge(value.as_table().unwrap()),
            Err("dock.content4.fill must be empty or one single-cell character".to_owned())
        );
        assert_eq!(config, original);
    }
}
