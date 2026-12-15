use std::error::Error;
use std::path::PathBuf;

use halbarad_command::{Command, CommandOwner};
use halbarad_engine::{EngineAction, EngineEvent, MudEngine};
use halbarad_shell::{Notice, PromptEchoPolicy, ShellSubmission, TerminalShell};

use super::actions::{ActionOutcome, Outbound, apply_engine_action};
use super::connection::AppConnection;
use super::engine::AppEngine;
use super::notice::{apply_notice, usage_notice};
use super::outcome::ShellOutcome;
use super::user_state::SubmissionDraft;

pub(super) fn handle_submit(
    ui: &mut TerminalShell,
    engine: &mut AppEngine,
    connection: &AppConnection,
    endpoint: &str,
    submission: ShellSubmission,
    outbound: &mut Outbound,
) -> Result<(Option<ShellOutcome>, SubmissionDraft), Box<dyn Error>> {
    let mut draft = SubmissionDraft::from_shell(submission);
    for index in 0..draft.fragment_count() {
        let line = draft.fragment_text(index).to_owned();
        if let Some((command, args)) = Command::parse_for(CommandOwner::App, &line) {
            match command {
                Command::Config => {
                    return Ok((
                        Some(ShellOutcome::ReloadConfig(if args.is_empty() {
                            None
                        } else {
                            Some(PathBuf::from(args))
                        })),
                        draft,
                    ));
                }
                Command::Connect => {
                    if args.is_empty() {
                        if connection.is_connected() {
                            apply_notice(
                                ui,
                                Notice::info(format!("already connected to {endpoint}")),
                            )?;
                        } else {
                            apply_notice(ui, usage_notice(Command::Connect))?;
                        }
                        continue;
                    }
                    if connection.is_connected() && args == endpoint {
                        apply_notice(ui, Notice::info(format!("already connected to {args}")))?;
                        continue;
                    }
                    return Ok((Some(ShellOutcome::Connect(args.to_owned())), draft));
                }
                Command::Disconnect => {
                    if args.is_empty() {
                        return Ok((Some(ShellOutcome::Disconnect), draft));
                    }
                    apply_notice(ui, usage_notice(Command::Disconnect))?;
                    continue;
                }
                Command::PromptEcho => {
                    match PromptEchoPolicy::parse(args) {
                        Some(policy) => ui.set_prompt_echo(policy),
                        None => apply_notice(ui, usage_notice(Command::PromptEcho))?,
                    }
                    continue;
                }
                Command::Gmcp
                | Command::Password
                | Command::Quit
                | Command::Load
                | Command::Reload
                | Command::Unload
                | Command::Scripts => unreachable!("parse_for filters app commands"),
            }
        }
        let mut expansions = Vec::new();
        for action in engine.apply(EngineEvent::Input(line)) {
            if let EngineAction::SubmitInput(text) = &action {
                expansions.push(text.clone());
            }
            if matches!(
                apply_engine_action(ui, action, outbound)?,
                ActionOutcome::Quit
            ) {
                draft.set_expansions(index, expansions);
                return Ok((Some(ShellOutcome::Quit), draft));
            }
        }
        draft.set_expansions(index, expansions);
    }
    Ok((None, draft))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_commands_parse_from_the_shared_registry() {
        assert_eq!(
            Command::parse_for(CommandOwner::App, "/config shell.toml"),
            Some((Command::Config, "shell.toml"))
        );
        assert_eq!(
            Command::parse_for(CommandOwner::App, "/config a/b c.toml"),
            Some((Command::Config, "a/b c.toml"))
        );
        assert_eq!(
            Command::parse_for(CommandOwner::App, "/config"),
            Some((Command::Config, ""))
        );
        assert_eq!(
            Command::parse_for(CommandOwner::App, "/configuration shell.toml"),
            None
        );
        assert_eq!(
            Command::parse_for(CommandOwner::App, "/connect host:1"),
            Some((Command::Connect, "host:1"))
        );
        assert_eq!(
            Command::parse_for(CommandOwner::App, "/disconnect"),
            Some((Command::Disconnect, ""))
        );
    }
}
