//! Single source for the in-app help pane and command completion names.

use halbarad_shell::{ShellConfig, keybinding_help_lines};
use halbarad_slash_commands::{COMMANDS, CommandSpec};

/// Populate the shell help pane and completion candidates.
pub(super) fn apply(shell: &mut ShellConfig) {
    shell.help = help_lines();
    shell.completions = COMMANDS.iter().map(|spec| spec.name.to_owned()).collect();
}

fn help_lines() -> Vec<String> {
    let mut lines = vec!["\x1b[1mKey bindings\x1b[0m".to_owned()];
    lines.extend(keybinding_help_lines());
    lines.push("\x1b[1mCommands\x1b[0m".to_owned());
    lines.extend(COMMANDS.iter().flat_map(command_help_lines));
    lines
}

fn command_help_lines(spec: &CommandSpec) -> Vec<String> {
    if spec.args.is_empty() {
        return vec![format!("{:<16}{}", spec.name, spec.description)];
    }
    let line = format!("{:<16}{:<20}{}", spec.name, spec.args, spec.description);
    if line.chars().count() <= 80 {
        vec![line]
    } else {
        vec![
            format!("{:<16}{}", spec.name, spec.description),
            format!("{:<16}{}", "", spec.args),
        ]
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
            "/scripts",
            "/prompt-echo",
            "F1              toggle help",
            "Esc             cancel search",
            "Ctrl-R          reverse search",
            "Ctrl-Backspace",
            "Alt-Delete",
        ] {
            assert!(
                shell.help.iter().any(|line| line.contains(expected)),
                "missing help entry: {expected}"
            );
        }
    }

    #[test]
    fn help_places_commands_after_key_bindings() {
        let mut shell = ShellConfig::default();
        apply(&mut shell);
        let key_heading = shell
            .help
            .iter()
            .position(|line| line == "\x1b[1mKey bindings\x1b[0m")
            .expect("missing key bindings heading");
        let commands_heading = shell
            .help
            .iter()
            .position(|line| line == "\x1b[1mCommands\x1b[0m")
            .expect("missing commands heading");
        assert!(key_heading < commands_heading);
        assert!(
            shell.help[..commands_heading]
                .iter()
                .any(|line| line.contains("F1") && line.contains("toggle help"))
        );
        assert!(
            shell.help[commands_heading..]
                .iter()
                .any(|line| line.contains("/config"))
        );
    }

    #[test]
    fn long_command_usage_moves_to_a_continuation_line() {
        let packages = COMMANDS
            .iter()
            .find(|spec| spec.name == "/packages")
            .expect("missing /packages spec");
        let lines = command_help_lines(packages);
        assert_eq!(lines.len(), 2);
        assert_eq!(
            lines[0],
            format!("{:<16}{}", packages.name, packages.description)
        );
        assert_eq!(lines[1].trim_start(), packages.args);
        assert!(lines[0].chars().count() <= 80);
        assert!(lines[1].chars().count() > 80);

        let config = COMMANDS
            .iter()
            .find(|spec| spec.name == "/config")
            .expect("missing /config spec");
        assert_eq!(command_help_lines(config).len(), 1);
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
