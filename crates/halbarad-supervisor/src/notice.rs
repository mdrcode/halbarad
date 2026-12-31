use halbarad_shell::{Notice, Shell, ShellAction};
use halbarad_slash_commands::Command;
use halbarad_transcript::Transcript;

use super::boxed_error;

pub(super) fn apply_notice<S: Shell>(
    ui: &mut S,
    notice: Notice,
    transcript: &mut Transcript,
) -> anyhow::Result<()> {
    ui.apply_action(ShellAction::Notice(notice), transcript)
        .map_err(boxed_error)?;
    Ok(())
}

pub(super) fn usage_text(command: Command) -> String {
    format!("usage: {}", command.usage())
}

pub(super) fn usage_notice(command: Command) -> Notice {
    Notice::warning(usage_text(command))
}

pub(super) fn unknown_command_notice(line: &str) -> Notice {
    let name = line.split_once(' ').map_or(line, |(name, _)| name);
    Notice::warning(format!("unknown command: {name}"))
}

pub(super) fn already_connected_notice(endpoint: &str) -> Notice {
    Notice::info(format!("already connected to {endpoint}; disconnect first"))
}

pub(super) fn no_connect_target_notice() -> Notice {
    Notice::error("no connect target; use /connect <endpoint|preset>")
}

pub(super) fn fixed_target_notice(target: &str) -> Notice {
    Notice::error(format!(
        "target fixed to {target}, use /connect to reconnect; restart to specify a new target"
    ))
}

pub(super) fn busy_message(active: &str) -> String {
    format!("{active} is still in progress; wait for it to finish")
}
