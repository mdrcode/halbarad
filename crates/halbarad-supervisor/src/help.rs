//! Single source for the in-app help pane and command completion names.

use halbarad_command::{COMMANDS, CommandSpec};
use halbarad_shell::ShellConfig;

/// Populate the shell help pane and completion candidates.
pub(super) fn apply(shell: &mut ShellConfig) {
    shell.help = help_lines();
    shell.completions = COMMANDS.iter().map(|spec| spec.name.to_owned()).collect();
}

fn help_lines() -> Vec<String> {
    let mut lines = [
        "\x1b[1mKey bindings\x1b[0m",
        "Enter           submit; blank line",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect::<Vec<_>>();
    lines.extend(COMMANDS.iter().map(command_help_line));
    lines.extend(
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
            "Ctrl-R          reverse history search",
            "Tab             empty/history: history; else complete",
            "Shift-Tab       cycle completions backward",
            "PageUp/PageDown scroll this pane",
            "F1              close help",
            "Ctrl-C          quit",
            "Paste           bracketed paste",
        ]
        .into_iter()
        .map(str::to_owned),
    );
    lines
}

fn command_help_line(spec: &CommandSpec) -> String {
    if spec.args.is_empty() {
        format!("{:<16}{}", spec.name, spec.description)
    } else {
        format!("{:<16}{:<20}{}", spec.name, spec.args, spec.description)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn help_contains_app_and_script_commands() {
        let mut shell = ShellConfig::default();
        apply(&mut shell);
        for expected in [
            "/config",
            "/connect",
            "/disconnect",
            "/globals",
            "/reset",
            "/scripts",
            "/prompt-echo",
            "F1",
        ] {
            assert!(
                shell.help.iter().any(|line| line.contains(expected)),
                "missing help entry: {expected}"
            );
        }
    }

    #[test]
    fn completions_contain_every_registered_command() {
        let mut shell = ShellConfig::default();
        apply(&mut shell);
        for spec in COMMANDS {
            assert!(
                shell.completions.iter().any(|command| command == spec.name),
                "missing completion: {}",
                spec.name
            );
            assert!(
                shell.help.iter().any(|line| line.contains(spec.name)),
                "missing help entry: {}",
                spec.name
            );
        }
    }

    #[test]
    fn shell_config_does_not_advertise_fixture_commands() {
        let mut config = ShellConfig::default();
        apply(&mut config);
        assert!(!config.banner.contains("stream"));
        assert!(!config.help.iter().any(|line| line.contains("stream")));
        assert!(
            !config
                .completions
                .iter()
                .any(|command| command == "stream" || command == "/stream")
        );
    }
}
