use std::error::Error;
use std::path::PathBuf;

use halbarad_command::{Command, CommandOwner};
use halbarad_engine::{EngineAction, EngineEvent, MudEngine};
use halbarad_shell::{Notice, PromptEchoPolicy, ShellSubmission, TerminalShell};
use halbarad_user_state::{InputExpansion, InputFragment, SubmissionRecord};

use super::actions::{ActionOutcome, Outbound, apply_engine_action};
use super::connection::AppConnection;
use super::engine::AppEngine;
use super::notice::{apply_notice, usage_notice};
use super::outcome::ShellOutcome;

#[derive(Clone, Debug, PartialEq, Eq)]
struct FragmentDraft {
    fragment: String,
    repeat_count: u32,
    expansions: Vec<String>,
}

/// In-memory submission captured while the app dispatches and flushes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SubmissionDraft {
    raw_input: String,
    recalled_history: bool,
    repeat_count: u32,
    fragments: Vec<FragmentDraft>,
}

impl SubmissionDraft {
    fn from_shell(submission: ShellSubmission) -> Self {
        Self {
            raw_input: submission.raw_input,
            recalled_history: submission.recalled_history,
            repeat_count: submission.repeat_count,
            fragments: submission
                .fragments
                .into_iter()
                .map(|fragment| FragmentDraft {
                    fragment: fragment.fragment,
                    repeat_count: fragment.repeat_count,
                    expansions: Vec::new(),
                })
                .collect(),
        }
    }

    fn fragment_count(&self) -> usize {
        self.fragments.len()
    }

    fn fragment_text(&self, index: usize) -> &str {
        &self.fragments[index].fragment
    }

    fn set_expansions(&mut self, index: usize, expansions: Vec<String>) {
        self.fragments[index].expansions = expansions;
    }

    pub(super) fn into_record(self, include_expansions: bool) -> SubmissionRecord {
        SubmissionRecord {
            raw_input: self.raw_input,
            recalled_history: self.recalled_history,
            repeat_count: self.repeat_count,
            fragments: self
                .fragments
                .into_iter()
                .map(|fragment| InputFragment {
                    fragment: fragment.fragment,
                    repeat_count: fragment.repeat_count,
                    expansions: if include_expansions {
                        fragment
                            .expansions
                            .into_iter()
                            .map(|expanded_input| InputExpansion { expanded_input })
                            .collect()
                    } else {
                        Vec::new()
                    },
                })
                .collect(),
        }
    }
}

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
    use halbarad_shell::ShellFragment;

    #[test]
    fn draft_keeps_expansions_only_when_flushed() {
        let submission = ShellSubmission {
            raw_input: "shoot".to_owned(),
            recalled_history: true,
            repeat_count: 1,
            fragments: vec![ShellFragment {
                fragment: "shoot".to_owned(),
                repeat_count: 1,
            }],
        };
        let mut draft = SubmissionDraft::from_shell(submission);
        draft.set_expansions(0, vec!["shoot bear".to_owned(), "look".to_owned()]);

        let flushed = draft.clone().into_record(true);
        assert_eq!(flushed.fragments[0].expansions.len(), 2);
        assert_eq!(
            flushed.fragments[0].expansions[0].expanded_input,
            "shoot bear"
        );
        assert!(flushed.recalled_history);

        let short_circuited = draft.into_record(false);
        assert!(short_circuited.fragments[0].expansions.is_empty());
        assert_eq!(short_circuited.fragments[0].fragment, "shoot");
    }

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
