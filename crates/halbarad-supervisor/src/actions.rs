use halbarad_engine::{CompletionHint as EngineCompletionHint, EngineAction};
use halbarad_input::{CompletionHint, CompletionScope};

use super::boxed_error;
use halbarad_shell::{Notice, Shell, ShellAction};
use halbarad_transcript::Transcript;
use halbarad_user_state::ContextTracker;

use super::notice::apply_notice;

#[derive(Default)]
pub(super) struct Outbound {
    pub(super) inputs: Vec<String>,
    pub(super) gmcp: Vec<String>,
}

pub(super) fn apply_engine_action<S: Shell>(
    ui: &mut S,
    context: &mut ContextTracker,
    action: EngineAction,
    outbound: &mut Outbound,
    transcript: &mut Transcript,
) -> anyhow::Result<()> {
    match action {
        EngineAction::ScriptOutput(text) => {
            present(ui, ShellAction::ScriptOutput(text), transcript)?
        }
        EngineAction::EngineOutput(text) => {
            present(ui, ShellAction::EngineOutput(text), transcript)?
        }
        EngineAction::ServerPrompt(prompt) => {
            present(ui, ShellAction::ServerPrompt(prompt), transcript)?
        }
        EngineAction::ServerLine { line, annotations } => present(
            ui,
            ShellAction::ServerLine { line, annotations },
            transcript,
        )?,
        EngineAction::ClearPrompt => present(ui, ShellAction::ClearPrompt, transcript)?,
        EngineAction::Readiness(ready) => present(ui, ShellAction::Readiness(ready), transcript)?,
        EngineAction::Secret(enabled) => present(ui, ShellAction::Secret(enabled), transcript)?,
        EngineAction::CharacterMode(enabled) => {
            present(ui, ShellAction::CharacterMode(enabled), transcript)?
        }
        EngineAction::SetCharacter(name) => {
            let _ = context.observe_character(&name);
        }
        EngineAction::ClearCharacter => {
            let _ = context.clear_character();
        }
        EngineAction::SetContextAnnotation(annotation) => present(
            ui,
            ShellAction::SetContextAnnotation(annotation),
            transcript,
        )?,
        EngineAction::ClearContextAnnotation(kind) => {
            present(ui, ShellAction::ClearContextAnnotation(kind), transcript)?
        }
        EngineAction::ClearContextAnnotations => {
            present(ui, ShellAction::ClearContextAnnotations, transcript)?
        }
        EngineAction::Notify { title, body } => {
            present(ui, ShellAction::Notify { title, body }, transcript)?
        }
        EngineAction::Notice(text) => apply_notice(ui, Notice::info(text), transcript)?,
        EngineAction::Warning(text) => apply_notice(ui, Notice::warning(text), transcript)?,
        EngineAction::Error(text) => apply_notice(ui, Notice::error(text), transcript)?,
        EngineAction::ReplaceHints(hints) => {
            let hints = hints.into_iter().map(input_completion_hint).collect();
            present(ui, ShellAction::ReplaceHints(hints), transcript)?;
        }
        EngineAction::SubmitInput(text) => outbound.inputs.push(text),
        EngineAction::SubmitSecret => {}
        EngineAction::SendGmcp(message) => outbound.gmcp.push(message),
    }
    Ok(())
}

fn present<S: Shell>(
    ui: &mut S,
    action: ShellAction,
    transcript: &mut Transcript,
) -> anyhow::Result<()> {
    ui.apply_action(action, transcript).map_err(boxed_error)?;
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
