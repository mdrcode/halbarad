use std::error::Error;

use halbarad_engine::EngineAction;
use halbarad_shell::{Notice, ShellAction, TerminalShell};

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
    action: EngineAction,
    outbound: &mut Outbound,
) -> Result<ActionOutcome, Box<dyn Error>> {
    match action {
        EngineAction::Print(text) => present(ui, ShellAction::Print(text))?,
        EngineAction::ServerPrompt(prompt) => present(ui, ShellAction::ServerPrompt(prompt))?,
        EngineAction::ServerLine(line) => present(ui, ShellAction::ServerLine(line))?,
        EngineAction::ClearPrompt => present(ui, ShellAction::ClearPrompt)?,
        EngineAction::Readiness(ready) => present(ui, ShellAction::Readiness(ready))?,
        EngineAction::Secret(enabled) => present(ui, ShellAction::Secret(enabled))?,
        EngineAction::CharacterMode(enabled) => present(ui, ShellAction::CharacterMode(enabled))?,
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

fn present(ui: &mut TerminalShell, action: ShellAction) -> Result<(), Box<dyn Error>> {
    ui.apply_action(action)
}
