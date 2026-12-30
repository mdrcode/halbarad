//! Effective runtime configuration and shell presentation types.

use std::path::Path;

use halbarad_tui::{DockLayout, DockOrder};

use crate::config_node::{ConfigNode, ConfigNodeOverrides};
use crate::keymap::Keymap;
use crate::runtime_nodes::{
    BannerNode, CompoundDelimiterNode, DockNode, KeymapNode, RuntimeOverrides, ShellBindingsNode,
};

pub(crate) const DEFAULT_BANNER: &str =
    "Halbarad shell\nConnection: ${endpoint}\nF1 help; Ctrl-C quits.";

/// Templates that bind shell variables to non-dock surfaces.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShellBindings {
    pub title: String,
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

    /// Merge typed runtime overrides into this config.
    ///
    /// Absent fields preserve their current values. Each node's override
    /// applies its policy: `banner` and `compound_delimiter` replace the whole
    /// value, while `dock`, `shell_bindings`, and `keymap` merge specified
    /// fields/entries.
    pub fn merge(&mut self, overrides: &RuntimeOverrides) {
        if let Some(shell_bindings) = &overrides.shell_bindings {
            ShellBindingsNode::apply_overrides(&mut self.shell_bindings, shell_bindings);
        }
        if let Some(dock) = &overrides.dock {
            DockNode::apply_overrides(&mut self.dock, dock);
        }
        if let Some(compound_delimiter) = &overrides.compound_delimiter {
            CompoundDelimiterNode::apply_overrides(
                &mut self.compound_delimiter,
                compound_delimiter,
            );
        }
        if let Some(banner) = &overrides.banner {
            BannerNode::apply_overrides(&mut self.banner, banner);
        }
        if let Some(keymap) = &overrides.keymap {
            KeymapNode::apply_overrides(&mut self.keymap, keymap);
        }
    }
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
        let user_keymap: toml::Table = toml::from_str("[keymap]\n\"ctrl-l\" = \"quit\"\n").unwrap();
        config.keymap = KeymapNode::read(&user_keymap, None).unwrap();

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
        let overrides = RuntimeOverrides::from_toml(value.as_table().unwrap(), None).unwrap();
        config.merge(&overrides);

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
}
