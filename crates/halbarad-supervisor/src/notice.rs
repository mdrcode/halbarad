use halbarad_command::Command;
use halbarad_shell::{MudShell, Notice, ShellAction};

use super::boxed_error;

pub(super) fn apply_notice<S: MudShell>(ui: &mut S, notice: Notice) -> anyhow::Result<()> {
    ui.apply_action(ShellAction::Notice(notice))
        .map_err(boxed_error)?;
    Ok(())
}

pub(super) fn usage_text(command: Command) -> String {
    format!("usage: {}", command.usage())
}

pub(super) fn usage_notice(command: Command) -> Notice {
    Notice::warning(usage_text(command))
}
