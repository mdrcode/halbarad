//! Shell prompt, status, banner, and help configuration.

use halbarad_engine::{local_command_help, local_command_names};
use halbarad_renderer::DockOrder;

/// Variables supplied by the shell itself, never read from Lua.
pub(crate) const BUILTIN_VARIABLES: [&str; 4] = ["endpoint", "status", "mode", "prompt"];

/// Local command that loads shell config at runtime.
pub(crate) const CONFIG_COMMAND: &str = "/config";

/// Templates that bind shell variables to dock surfaces.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShellBindings {
    pub title: String,
    pub status_left: String,
    pub status_right: String,
    pub status2: String,
}

impl ShellBindings {
    fn from_toml(text: &str) -> Result<Self, String> {
        let value: toml::Value = toml::from_str(text).map_err(|error| error.to_string())?;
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
            while let Some(start) = rest.find("${") {
                let after = &rest[start + 2..];
                let Some(end) = after.find('}') else {
                    break;
                };
                let name = &after[..end];
                if !name.is_empty()
                    && !BUILTIN_VARIABLES.contains(&name)
                    && !names.iter().any(|existing| existing == name)
                {
                    names.push(name.to_owned());
                }
                rest = &after[end + 1..];
            }
        }
        names
    }
}

/// Parsed shell config document.
///
/// The document is intentionally open: unknown sections and keys are ignored.
/// Known sections that are absent use defaults. Today only `[shell.bindings]`
/// is understood.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShellConfigFile {
    pub bindings: ShellBindings,
}

impl ShellConfigFile {
    /// Load a config document from a TOML file.
    pub fn from_file(path: impl AsRef<std::path::Path>) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|error| error.to_string())?;
        Self::from_toml(&text)
    }

    /// Parse a config document from TOML text.
    pub fn from_toml(text: &str) -> Result<Self, String> {
        Ok(Self {
            bindings: ShellBindings::from_toml(text)?,
        })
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
    /// Template for the GMCP character name. Empty hides it; set to
    /// `"\x1b[2m{name}\x1b[0m"` to re-enable the top-right name.
    pub name_template: String,
    /// Template for the GMCP vitals HUD. Empty hides it.
    pub vitals_template: String,
    /// Template for active Group conditions. Empty hides them.
    pub conditions_template: String,
    /// Template for the current room occupants. `{room}`, `{area}`, `{terrain}`,
    /// and `{exits}` expose `Room.Info`. Empty leaves a blank reserved row so the
    /// dock height stays stable.
    pub room_chars_template: String,
    /// Template for the completion carousel. Empty hides it.
    pub completion_template: String,
    /// Window title template. `{threat}` is a bracket-prefixed attacker list
    /// while under attack; `{attackers}` is the comma-separated names,
    /// `{combat}` is the combat marker, `{attacker_count}` is the count,
    /// `{mud}` is the MSSP server name and `{mud_suffix}` is `" - name"` when
    /// known. `{name}` is the GMCP character name, `{name_suffix}` is
    /// `" - name"` when known, and `{vitals}` / `{vitals_suffix}` carry HP,
    /// mana, and moves, preferring the descriptive MUME strings when present
    /// (shown bare, e.g. `Fine Warm Tired`).
    /// Individual `{hp}`, `{hp-string}`, `{maxhp}`, `{mana}`, `{mana-string}`,
    /// `{maxmana}`, `{moves}`, `{mp-string}`, and `{maxmoves}` values are also
    /// available. `{room}`, `{area}`, `{terrain}`, `{exits}`, and `{room_suffix}`
    /// expose `Room.Info`.
    pub title_template: String,
    /// User bindings from shell variables to surfaces. Empty templates keep the
    /// current typed dock behavior.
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
}

impl Default for ShellConfig {
    fn default() -> Self {
        Self {
            input_leader: "\x1b[36m>\x1b[0m ".to_owned(),
            secret_leader: "\x1b[35mpassword>\x1b[0m ".to_owned(),
            busy_leader: "○◎○"
                .chars()
                .map(|frame| format!("\x1b[36m{frame}\x1b[0m"))
                .collect(),
            name_template: String::new(),
            vitals_template: "\x1b[2m{mood} {position}\x1b[0m".to_owned(),
            conditions_template: "\x1b[2m{conditions}\x1b[0m".to_owned(),
            room_chars_template: "\x1b[2mroom: {chars}\x1b[0m".to_owned(),
            completion_template: "\x1b[2m{completion}\x1b[0m".to_owned(),
            title_template: "{threat}Halbarad{mud_suffix}{name_suffix}{vitals_suffix}".to_owned(),
            bindings: ShellBindings::default(),
            dock_order: DockOrder::default(),
            compound_delimiter: ';',
            completions: local_command_names()
                .chain([CONFIG_COMMAND])
                .map(str::to_owned)
                .collect(),
            completion_preview_chars: 4,
            status: "\x1b[2m{status}\x1b[0m".to_owned(),
            banner: "Halbarad shell\nConnection: {endpoint}\n".to_owned(),
            help: default_help(),
            chrome: halbarad_renderer::DockChrome::default(),
        }
    }
}

fn default_help() -> Vec<String> {
    let mut help = vec![
        "\x1b[1mKey bindings\x1b[0m".to_owned(),
        "Enter           submit; blank line".to_owned(),
    ];
    help.extend(local_command_help());
    help.push(format!("{:<16}load shell config from TOML", CONFIG_COMMAND));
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

/// Expand `{name}` and `${name}` placeholders in a shell template.
///
/// Missing `${name}` values expand to empty; missing `{name}` placeholders stay
/// literal for compatibility with typed templates.
pub fn expand_template(template: &str, variables: &[(&str, &str)]) -> String {
    fn lookup<'a>(name: &str, variables: &[(&str, &'a str)]) -> Option<&'a str> {
        variables
            .iter()
            .find(|(candidate, _)| *candidate == name)
            .map(|(_, value)| *value)
    }

    let mut output = String::with_capacity(template.len());
    let mut offset = 0;
    while offset < template.len() {
        let rest = &template[offset..];
        if let Some(after) = rest.strip_prefix("${") {
            if let Some(end) = after.find('}') {
                let name = &after[..end];
                if let Some(value) = lookup(name, variables) {
                    output.push_str(value);
                }
                offset += 2 + end + 1;
                continue;
            }
        }
        if let Some(after) = rest.strip_prefix('{') {
            if let Some(end) = after.find('}') {
                let name = &after[..end];
                if let Some(value) = lookup(name, variables) {
                    output.push_str(value);
                } else {
                    output.push_str(&rest[..end + 2]);
                }
                offset += end + 2;
                continue;
            }
        }
        let character = rest.chars().next().expect("offset is in bounds");
        output.push(character);
        offset += character.len_utf8();
    }
    output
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
            expand_template("${known} ${unknown}", &[("known", "value")]),
            "value "
        );
        assert_eq!(
            expand_template("${status}", &[("status", "builtin"), ("status", "script")]),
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

    #[test]
    fn parses_bindings_from_toml() {
        let bindings = ShellConfigFile::from_toml(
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
        )
        .unwrap()
        .bindings;
        assert_eq!(bindings.title, "${title}");
        assert_eq!(bindings.status_left, "${char_status}");
        assert_eq!(bindings.status_right, "");
        assert_eq!(bindings.status2, "${room_chars}");
    }

    #[test]
    fn missing_bindings_section_is_empty() {
        let config = ShellConfigFile::from_toml("[future]\nenabled = true").unwrap();
        assert_eq!(config.bindings, ShellBindings::default());
    }

    #[test]
    fn default_config_has_templates() {
        let config = ShellConfig::default();
        assert!(config.status.contains("{status}"));
        assert!(config.banner.contains("{endpoint}"));
        assert!(config.name_template.is_empty());
        assert!(config.conditions_template.contains("{conditions}"));
        assert!(config.room_chars_template.contains("{chars}"));
        assert!(config.completion_template.contains("{completion}"));
        assert_eq!(config.completion_preview_chars, 4);
        assert!(config.title_template.contains("{threat}"));
        assert!(config.title_template.contains("{mud_suffix}"));
        assert!(config.title_template.contains("{name_suffix}"));
        assert!(config.title_template.contains("{vitals_suffix}"));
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
        assert_eq!(config.completions, expected);
        assert!(config.help.iter().any(|line| line.contains("/prompt-echo")));
    }
}
