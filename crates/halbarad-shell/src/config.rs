//! Shell prompt, status, banner, and help configuration.

use halbarad_engine::{local_command_help, local_command_names};
use halbarad_renderer::{DockChrome, DockOrder, DockSlot, RuleChrome};

use crate::keymap::Keymap;

/// Variables supplied by the shell itself, never read from Lua.
pub(crate) const BUILTIN_VARIABLES: [&str; 4] = ["endpoint", "status", "mode", "prompt"];

/// Local command that loads shell config at runtime.
pub(crate) const CONFIG_COMMAND: &str = "/config";

/// Local command that asks the app to connect.
pub(crate) const CONNECT_COMMAND: &str = "/connect";

/// Local command that asks the app to disconnect.
pub(crate) const DISCONNECT_COMMAND: &str = "/disconnect";

/// Templates that bind shell variables to dock surfaces.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShellBindings {
    pub title: String,
    pub status_left: String,
    pub status_right: String,
    pub status2: String,
}

impl ShellBindings {
    /// Extract bindings from an already-parsed config document.
    pub fn from_value(value: &toml::Value) -> Result<Self, String> {
        let table = value
            .get("shell")
            .and_then(toml::Value::as_table)
            .and_then(|shell| shell.get("bindings"))
            .and_then(toml::Value::as_table);
        let Some(table) = table else {
            return Ok(Self::default());
        };
        let field = |name: &str| {
            table
                .get(name)
                .and_then(toml::Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        Ok(Self {
            title: field("title"),
            status_left: field("status_left"),
            status_right: field("status_right"),
            status2: field("status2"),
        })
    }

    pub(crate) fn variable_names(&self) -> Vec<String> {
        let mut names = Vec::new();
        for template in [
            &self.title,
            &self.status_left,
            &self.status_right,
            &self.status2,
        ] {
            let mut rest = template.as_str();
            while let Some((_, name, next)) = next_binding(rest) {
                if !name.is_empty()
                    && !BUILTIN_VARIABLES.contains(&name)
                    && !names.iter().any(|existing| existing == name)
                {
                    names.push(name.to_owned());
                }
                rest = next;
            }
        }
        names
    }
}

/// Text templates and help content for a shell instance.
///
/// Templates support `{endpoint}`, `{status}`, `{mode}`, and `{prompt}` placeholders.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShellConfig {
    /// Local leader shown before idle input.
    pub input_leader: String,
    /// Local leader shown before secret input.
    pub secret_leader: String,
    /// Frames for the activity cell immediately left of the input leader while
    /// the server is not ready. Frames should occupy one display cell and match
    /// the leader's visual language. An empty list keeps the cell blank.
    pub busy_leader: Vec<String>,
    /// Template for the completion carousel. Empty hides it.
    pub completion_template: String,
    /// User bindings from shell variables to surfaces. Empty templates hide
    /// the surface.
    pub bindings: ShellBindings,
    /// Ordered live-dock sections below the stream/help area.
    pub dock_order: DockOrder,
    /// Delimiter used to split compound input; defaults to `;`.
    pub compound_delimiter: char,
    /// Command names offered as local completion candidates.
    pub completions: Vec<String>,
    /// Show the completion carousel automatically once the token reaches this
    /// many graphemes. Zero disables automatic preview.
    pub completion_preview_chars: usize,
    pub status: String,
    pub banner: String,
    pub help: Vec<String>,
    pub chrome: halbarad_renderer::DockChrome,
    pub keymap: Keymap,
}

impl Default for ShellConfig {
    fn default() -> Self {
        Self {
            input_leader: "\x1b[36m\u{276f}\x1b[0m ".to_owned(),
            secret_leader: "\x1b[35m\u{f023}\x1b[0m ".to_owned(),
            busy_leader: "○◎○"
                .chars()
                .map(|frame| format!("\x1b[36m{frame}\x1b[0m"))
                .collect(),
            completion_template: "\x1b[2m{completion}\x1b[0m".to_owned(),
            bindings: ShellBindings::default(),
            dock_order: DockOrder::default(),
            compound_delimiter: ';',
            completions: local_command_names()
                .chain([CONFIG_COMMAND, CONNECT_COMMAND, DISCONNECT_COMMAND])
                .map(str::to_owned)
                .collect(),
            completion_preview_chars: 4,
            status: "\x1b[2m{status}\x1b[0m".to_owned(),
            banner: "Halbarad shell\nConnection: {endpoint}\nType /prompt-echo; F1 help; Ctrl-C quits.\n"
                .to_owned(),
            help: default_help(),
            chrome: DockChrome {
                blank_before: true,
                top: RuleChrome {
                    fill: String::new(),
                    left: "{prompt}".to_owned(),
                    ..RuleChrome::default()
                },
                ..DockChrome::default()
            },
            keymap: Keymap::default(),
        }
    }
}

impl ShellConfig {
    /// Apply a `[shell]` table over the default configuration.
    pub fn from_value(value: &toml::Value) -> Result<Self, String> {
        let mut config = Self::default();
        let Some(shell) = value.get("shell").and_then(toml::Value::as_table) else {
            return Ok(config);
        };

        if let Some(value) = shell.get("input_leader") {
            config.input_leader = string_field(value, "shell.input_leader")?.to_owned();
        }
        if let Some(value) = shell.get("secret_leader") {
            config.secret_leader = string_field(value, "shell.secret_leader")?.to_owned();
        }
        if let Some(value) = shell.get("busy_leader") {
            config.busy_leader = string_array(value, "shell.busy_leader")?;
        }
        if let Some(value) = shell.get("completion_template") {
            config.completion_template =
                string_field(value, "shell.completion_template")?.to_owned();
        }
        if let Some(value) = shell.get("compound_delimiter") {
            let delimiter = string_field(value, "shell.compound_delimiter")?;
            let mut chars = delimiter.chars();
            config.compound_delimiter = match (chars.next(), chars.next()) {
                (Some(delimiter), None) => delimiter,
                _ => return Err("shell.compound_delimiter must be one character".to_owned()),
            };
        }
        if let Some(value) = shell.get("completion_preview_chars") {
            let count = value
                .as_integer()
                .ok_or_else(|| "shell.completion_preview_chars must be an integer".to_owned())?;
            config.completion_preview_chars = usize::try_from(count)
                .map_err(|_| "shell.completion_preview_chars must be non-negative".to_owned())?;
        }
        if let Some(value) = shell.get("status") {
            config.status = string_field(value, "shell.status")?.to_owned();
        }
        if let Some(value) = shell.get("banner") {
            config.banner = string_field(value, "shell.banner")?.to_owned();
        }
        if let Some(value) = shell.get("help") {
            config.help = string_array(value, "shell.help")?;
        }
        if let Some(value) = shell.get("completions") {
            config.completions = string_array(value, "shell.completions")?;
        }
        if let Some(value) = shell.get("dock_order") {
            config.dock_order = dock_order(value)?;
        }
        if let Some(value) = shell.get("chrome") {
            config.chrome = dock_chrome(value)?;
        }
        config.bindings = ShellBindings::from_value(value)?;
        config.keymap = Keymap::from_value(value)?;
        Ok(config)
    }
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
    let slots = string_array(value, "shell.dock_order")?
        .into_iter()
        .map(|name| match name.to_ascii_lowercase().as_str() {
            "chrome1" => Ok(DockSlot::Chrome1),
            "input" => Ok(DockSlot::Input),
            "chrome2" => Ok(DockSlot::Chrome2),
            "status1" => Ok(DockSlot::Status1),
            "status2" => Ok(DockSlot::Status2),
            other => Err(format!("unknown dock slot: {other}")),
        })
        .collect::<Result<Vec<_>, _>>()?;
    DockOrder::new(slots).map_err(|error| error.to_string())
}

fn dock_chrome(value: &toml::Value) -> Result<DockChrome, String> {
    let table = value
        .as_table()
        .ok_or_else(|| "shell.chrome must be a table".to_owned())?;
    let mut chrome = DockChrome::default();
    if let Some(value) = table.get("blank_before") {
        chrome.blank_before = value
            .as_bool()
            .ok_or_else(|| "shell.chrome.blank_before must be a boolean".to_owned())?;
    }
    if let Some(value) = table.get("top") {
        chrome.top = rule_chrome(value, chrome.top, "shell.chrome.top")?;
    }
    if let Some(value) = table.get("bottom") {
        chrome.bottom = match value {
            toml::Value::Boolean(false) => None,
            toml::Value::Table(_) => Some(rule_chrome(
                value,
                chrome.bottom.unwrap_or_default(),
                "shell.chrome.bottom",
            )?),
            _ => {
                return Err("shell.chrome.bottom must be a table or false".to_owned());
            }
        };
    }
    Ok(chrome)
}

fn rule_chrome(
    value: &toml::Value,
    mut chrome: RuleChrome,
    name: &str,
) -> Result<RuleChrome, String> {
    let table = value
        .as_table()
        .ok_or_else(|| format!("{name} must be a table"))?;
    if let Some(value) = table.get("fill") {
        chrome.fill = string_field(value, &format!("{name}.fill"))?.to_owned();
    }
    if let Some(value) = table.get("left") {
        chrome.left = string_field(value, &format!("{name}.left"))?.to_owned();
    }
    if let Some(value) = table.get("center") {
        chrome.center = string_field(value, &format!("{name}.center"))?.to_owned();
    }
    if let Some(value) = table.get("right") {
        chrome.right = string_field(value, &format!("{name}.right"))?.to_owned();
    }
    if let Some(value) = table.get("style") {
        chrome.style = string_field(value, &format!("{name}.style"))?.to_owned();
    }
    Ok(chrome)
}

fn default_help() -> Vec<String> {
    let mut help = vec![
        "\x1b[1mKey bindings\x1b[0m".to_owned(),
        "Enter           submit; blank line".to_owned(),
    ];
    help.extend(local_command_help());
    help.push(format!("{:<16}load shell config from TOML", CONFIG_COMMAND));
    help.push(format!("{:<16}connect to an endpoint", CONNECT_COMMAND));
    help.push(format!(
        "{:<16}close the current connection",
        DISCONNECT_COMMAND
    ));
    help.extend(
        [
            "Shift/Alt-Enter newline; Ctrl-J newline",
            "Shift-arrows    extend selection",
            "Shift-Home/End  extend selection",
            "Left/Right      move cursor",
            "Ctrl/Alt-Left/Right  move by word",
            "Alt-B/F          move by word",
            "Home/End Ctrl-A/E line start/end",
            "Backspace/Delete delete before/at cursor",
            "Ctrl-W Alt-Backspace delete word left",
            "Ctrl-U/K        delete to start/end",
            "Alt-D Ctrl-Delete delete word right",
            "Ctrl-Z/Y        undo/redo",
            "Up/Down Ctrl-P/N input history",
            "Tab             empty/history: history; else complete",
            "PageUp/PageDown scroll this pane",
            "F1              close help",
            "Ctrl-C          quit",
            "Paste           bracketed paste",
        ]
        .into_iter()
        .map(str::to_owned),
    );
    help
}

/// Expand `{name}` placeholders in a typed shell template.
pub fn expand_template(template: &str, variables: &[(&str, &str)]) -> String {
    let mut output = template.to_owned();
    for (name, value) in variables {
        output = output.replace(&format!("{{{name}}}"), value);
    }
    output
}

/// Expand `${name}` placeholders in a binding. Missing names expand empty.
pub(crate) fn expand_binding(template: &str, variables: &[(&str, &str)]) -> String {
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
    fn expands_known_placeholders_and_leaves_unknowns() {
        assert_eq!(
            expand_template(
                "{mode}: {status} @ {endpoint} {unknown}",
                &[
                    ("mode", "line"),
                    ("status", "ready"),
                    ("endpoint", "host:1")
                ]
            ),
            "line: ready @ host:1 {unknown}"
        );
        assert_eq!(
            expand_binding("${known} ${unknown}", &[("known", "value")]),
            "value "
        );
        assert_eq!(
            expand_binding("${status}", &[("status", "builtin"), ("status", "script")]),
            "builtin"
        );
    }

    #[test]
    fn bindings_collect_unique_variable_names() {
        let bindings = ShellBindings {
            title: "${title} ${title}".to_owned(),
            status_left: "${char_status} ${target}".to_owned(),
            status_right: "${status}".to_owned(),
            status2: "${char_status}".to_owned(),
        };
        assert_eq!(
            bindings.variable_names(),
            ["title", "char_status", "target"]
        );
    }

    fn parse_bindings(text: &str) -> ShellBindings {
        let value: toml::Value = toml::from_str(text).unwrap();
        ShellBindings::from_value(&value).unwrap()
    }

    #[test]
    fn parses_bindings_from_toml() {
        let bindings = parse_bindings(
            r#"
                [future]
                enabled = true

                [shell]
                theme = "default"

                [shell.bindings]
                title = "${title}"
                status_left = "${char_status}"
                status2 = "${room_chars}"
            "#,
        );
        assert_eq!(bindings.title, "${title}");
        assert_eq!(bindings.status_left, "${char_status}");
        assert_eq!(bindings.status_right, "");
        assert_eq!(bindings.status2, "${room_chars}");
    }

    #[test]
    fn missing_bindings_section_is_empty() {
        let bindings = parse_bindings("[future]\nenabled = true");
        assert_eq!(bindings, ShellBindings::default());
    }

    #[test]
    fn default_config_has_templates() {
        let config = ShellConfig::default();
        assert!(config.status.contains("{status}"));
        assert!(config.banner.contains("{endpoint}"));
        assert!(config.completion_template.contains("{completion}"));
        assert_eq!(config.completion_preview_chars, 4);
        assert_eq!(config.bindings, ShellBindings::default());
        assert_eq!(config.dock_order, DockOrder::default());
        assert!(
            config
                .completions
                .iter()
                .any(|command| command == CONFIG_COMMAND)
        );
        assert!(
            config
                .help
                .iter()
                .any(|line| line.starts_with(CONFIG_COMMAND))
        );
        let mut expected = local_command_names().map(str::to_owned).collect::<Vec<_>>();
        expected.push(CONFIG_COMMAND.to_owned());
        expected.push(CONNECT_COMMAND.to_owned());
        expected.push(DISCONNECT_COMMAND.to_owned());
        assert_eq!(config.completions, expected);
        assert!(config.help.iter().any(|line| line.contains("/prompt-echo")));
    }
}
