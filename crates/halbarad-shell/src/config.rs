//! Shell prompt, status, banner, and help configuration.

use halbarad_engine::{local_command_help, local_command_names};
use halbarad_renderer::DockOrder;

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
            dock_order: DockOrder::default(),
            compound_delimiter: ';',
            completions: local_command_names().map(str::to_owned).collect(),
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

/// Expand `{name}` placeholders in a shell template.
pub fn expand_template(template: &str, variables: &[(&str, &str)]) -> String {
    let mut output = template.to_owned();
    for (name, value) in variables {
        output = output.replace(&format!("{{{name}}}"), value);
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
        assert_eq!(config.dock_order, DockOrder::default());
        assert_eq!(
            config.completions,
            local_command_names().map(str::to_owned).collect::<Vec<_>>()
        );
        assert!(config.help.iter().any(|line| line.contains("/prompt-echo")));
    }
}
