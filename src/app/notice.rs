use std::error::Error;

use halbarad_command::Command;
use halbarad_shell::{Notice, ShellAction, TerminalShell};

pub(super) fn apply_notice(ui: &mut TerminalShell, notice: Notice) -> Result<(), Box<dyn Error>> {
    ui.apply_action(ShellAction::Notice(notice))
}

pub(super) fn usage_text(command: Command) -> String {
    format!("usage: {}", command.usage())
}

pub(super) fn usage_notice(command: Command) -> Notice {
    Notice::warning(usage_text(command))
}
