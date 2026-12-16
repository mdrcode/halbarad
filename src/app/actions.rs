use halbarad_engine::EngineAction;

use super::boxed_error;
use halbarad_shell::{Notice, ShellAction, TerminalShell};
use halbarad_user_state::{ContextAware, ContextTracker};

use super::notice::{apply_notice, usage_notice};

#[derive(Default)]
pub(super) struct Outbound {
    pub(super) inputs: Vec<String>,
    pub(super) gmcp: Vec<String>,
}

pub(super) enum ActionOutcome {
    Continue,
    SubmitSecret,
    Quit,
}

pub(super) fn apply_engine_action(
    ui: &mut TerminalShell,
    context: &mut ContextTracker,
    action: EngineAction,
    outbound: &mut Outbound,
) -> anyhow::Result<ActionOutcome> {
    match action {
        EngineAction::Print(text) => present(ui, ShellAction::Print(text))?,
        EngineAction::ServerPrompt(prompt) => present(ui, ShellAction::ServerPrompt(prompt))?,
        EngineAction::ServerLine(line) => present(ui, ShellAction::ServerLine(line))?,
        EngineAction::ClearPrompt => present(ui, ShellAction::ClearPrompt)?,
        EngineAction::Readiness(ready) => present(ui, ShellAction::Readiness(ready))?,
        EngineAction::Secret(enabled) => present(ui, ShellAction::Secret(enabled))?,
        EngineAction::CharacterMode(enabled) => present(ui, ShellAction::CharacterMode(enabled))?,
        EngineAction::GmcpCharName(name) => {
            let changed = match name {
                Some(name) => context.observe_character(&name),
                None => context.clear_character(),
            };
            if changed {
                ui.context_changed(context.current());
            }
        }
        EngineAction::StreamChunk(chunk) => present(ui, ShellAction::StreamChunk(chunk))?,
        EngineAction::EndStream => present(ui, ShellAction::EndStream)?,
        EngineAction::Notify { title, body } => present(ui, ShellAction::Notify { title, body })?,
        EngineAction::Notice(text) => apply_notice(ui, Notice::info(text))?,
        EngineAction::Warning(text) => apply_notice(ui, Notice::warning(text))?,
        EngineAction::Error(text) => apply_notice(ui, Notice::error(text))?,
        EngineAction::Usage(command) => apply_notice(ui, usage_notice(command))?,
        EngineAction::Status(status) => present(ui, ShellAction::Status(status))?,
        EngineAction::SubmitInput(text) => outbound.inputs.push(text),
        EngineAction::SubmitSecret => return Ok(ActionOutcome::SubmitSecret),
        EngineAction::SendGmcp(message) => outbound.gmcp.push(message),
        EngineAction::Quit => return Ok(ActionOutcome::Quit),
    }
    Ok(ActionOutcome::Continue)
}

fn present(ui: &mut TerminalShell, action: ShellAction) -> anyhow::Result<()> {
    ui.apply_action(action).map_err(boxed_error)?;
    Ok(())
}
