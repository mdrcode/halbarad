use halbarad_engine::{CompletionHint as EngineCompletionHint, EngineAction};
use halbarad_input::{CompletionHint, CompletionScope};

use super::boxed_error;
use halbarad_shell::{Notice, Shell, ShellAction};
use halbarad_user_state::ContextTracker;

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

pub(super) fn apply_engine_action<S: Shell>(
    ui: &mut S,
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
        EngineAction::ReplaceHints(hints) => {
            let hints = hints.into_iter().map(input_completion_hint).collect();
            present(ui, ShellAction::ReplaceHints(hints))?;
        }
        EngineAction::SubmitInput(text) => outbound.inputs.push(text),
        EngineAction::SubmitSecret => return Ok(ActionOutcome::SubmitSecret),
        EngineAction::SendGmcp(message) => outbound.gmcp.push(message),
        EngineAction::Quit => return Ok(ActionOutcome::Quit),
    }
    Ok(ActionOutcome::Continue)
}

fn present<S: Shell>(ui: &mut S, action: ShellAction) -> anyhow::Result<()> {
    ui.apply_action(action).map_err(boxed_error)?;
    Ok(())
}

fn input_completion_hint(hint: EngineCompletionHint) -> CompletionHint {
    CompletionHint {
        text: hint.text,
        scope: if hint.commands.is_empty() {
            CompletionScope::Any
        } else {
            CompletionScope::Commands(hint.commands)
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_completion_hints_convert_to_input_scopes() {
        assert_eq!(
            input_completion_hint(EngineCompletionHint {
                text: "Ithilien".to_owned(),
                commands: Vec::new(),
            }),
            CompletionHint {
                text: "Ithilien".to_owned(),
                scope: CompletionScope::Any,
            }
        );
        assert_eq!(
            input_completion_hint(EngineCompletionHint {
                text: "stonedoor".to_owned(),
                commands: vec!["o".to_owned(), "open".to_owned()],
            }),
            CompletionHint {
                text: "stonedoor".to_owned(),
                scope: CompletionScope::Commands(vec!["o".to_owned(), "open".to_owned()]),
            }
        );
    }
}
