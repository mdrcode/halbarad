//! Single source for the in-app help pane and command completion names.

use halbarad_shell::ShellConfig;

const CONFIG_COMMAND: &str = "/config";
const CONNECT_COMMAND: &str = "/connect";
const DISCONNECT_COMMAND: &str = "/disconnect";

const COMMANDS: &[&str] = &[
    "/gmcp",
    "/password",
    "/prompt-echo",
    "/quit",
    CONFIG_COMMAND,
    CONNECT_COMMAND,
    DISCONNECT_COMMAND,
    "/load",
    "/reload",
    "/unload",
    "/scripts",
];

/// Populate the shell help pane and completion candidates.
pub(crate) fn apply(shell: &mut ShellConfig) {
    shell.help = help_lines();
    shell.completions = COMMANDS
        .iter()
        .map(|command| (*command).to_owned())
        .collect();
}

fn help_lines() -> Vec<String> {
    [
        "\x1b[1mKey bindings\x1b[0m",
        "Enter           submit; blank line",
        "/gmcp           <module> on|off",
        "/password       masked secret input",
        "/prompt-echo    inline|separate|off",
        "/quit           quit",
        "/config         reload current config or load from TOML",
        "/connect        connect to an endpoint",
        "/disconnect     close the current connection",
        "/load           <path>    load a Luau script",
        "/reload         <path>    reload a loaded Luau script",
        "/unload         <path>    unload a loaded Luau script",
        "/scripts        list loaded scripts",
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
    .map(str::to_owned)
    .collect()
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
            "/load",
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
    fn completions_contain_app_and_script_commands() {
        let mut shell = ShellConfig::default();
        apply(&mut shell);
        for expected in ["/config", "/connect", "/disconnect", "/load", "/quit"] {
            assert!(
                shell.completions.iter().any(|command| command == expected),
                "missing completion: {expected}"
            );
        }
    }
}
