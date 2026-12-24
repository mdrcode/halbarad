use std::path::{Path, PathBuf};

use halbarad_command::{Command, CommandOwner};
use halbarad_engine::{Engine, EngineAction, EngineEvent, TelnetEngine};
use halbarad_input::InputLine;
use halbarad_script::ScriptedEngine;
use halbarad_shell::{PromptEchoPolicy, Shell};
use halbarad_transcript::Transcript;
use halbarad_user_state::{
    ContextTracker, SubmittedLine, SubmittedLineExpansion, SubmittedLineFragment,
};

use super::actions::{Outbound, apply_engine_action};
use super::connection::ConnectionSlot;
use super::notice::{already_connected_notice, apply_notice, usage_notice};
use super::outcome::ShellOutcome;
use super::script_commands;

fn submitted_line_from_input_line(input_line: InputLine) -> SubmittedLine {
    SubmittedLine {
        raw_input: input_line.raw_input,
        recalled_history: input_line.recalled_history,
        repeat_count: input_line.repeat_count,
        fragments: input_line
            .fragments
            .into_iter()
            .map(|fragment| SubmittedLineFragment {
                fragment: fragment.fragment,
                repeat_count: fragment.repeat_count,
                expansions: Vec::new(),
            })
            .collect(),
    }
}

pub(super) fn discard_unflushed_expansions(submitted_line: &mut SubmittedLine) {
    for fragment in &mut submitted_line.fragments {
        fragment.expansions.clear();
    }
}

pub(super) fn handle_submit<S: Shell>(
    ui: &mut S,
    context: &mut ContextTracker,
    engine: &mut ScriptedEngine<TelnetEngine>,
    connection: &ConnectionSlot,
    script_root: Option<&Path>,
    endpoint: &str,
    input_line: InputLine,
    outbound: &mut Outbound,
    transcript: &mut Transcript,
) -> anyhow::Result<(Option<ShellOutcome>, SubmittedLine)> {
    let mut submitted_line = submitted_line_from_input_line(input_line);
    for index in 0..submitted_line.fragments.len() {
        let line = submitted_line.fragments[index].fragment.clone();
        if let Some((command, args)) = Command::parse_for(CommandOwner::App, &line) {
            match command {
                Command::Config => {
                    if args.is_empty() {
                        return Ok((Some(ShellOutcome::ShowConfig), submitted_line));
                    }
                    return Ok((
                        Some(ShellOutcome::LoadConfig(PathBuf::from(args))),
                        submitted_line,
                    ));
                }
                Command::Connect => {
                    if connection.is_connected() {
                        apply_notice(ui, already_connected_notice(endpoint), transcript)?;
                        continue;
                    }
                    if args.is_empty() {
                        apply_notice(ui, usage_notice(Command::Connect), transcript)?;
                        continue;
                    }
                    return Ok((Some(ShellOutcome::Connect(args.to_owned())), submitted_line));
                }
                Command::Disconnect => {
                    if args.is_empty() {
                        return Ok((Some(ShellOutcome::Disconnect), submitted_line));
                    }
                    apply_notice(ui, usage_notice(Command::Disconnect), transcript)?;
                    continue;
                }
                Command::PromptEcho => {
                    match PromptEchoPolicy::parse(args) {
                        Some(policy) => ui.set_prompt_echo(policy),
                        None => apply_notice(ui, usage_notice(Command::PromptEcho), transcript)?,
                    }
                    continue;
                }
                Command::Reset => {
                    if args.is_empty() {
                        return Ok((Some(ShellOutcome::Reset), submitted_line));
                    }
                    apply_notice(ui, usage_notice(Command::Reset), transcript)?;
                    continue;
                }
                Command::Quit => {
                    if args.is_empty() {
                        return Ok((Some(ShellOutcome::Quit), submitted_line));
                    }
                    apply_notice(ui, usage_notice(Command::Quit), transcript)?;
                    continue;
                }
                Command::Globals | Command::Scripts => {
                    let actions = script_commands::handle(engine, command, args, script_root);
                    apply_submitted_actions(
                        actions,
                        &mut submitted_line,
                        index,
                        ui,
                        context,
                        outbound,
                        transcript,
                    )?;
                    continue;
                }
                Command::Password => unreachable!("parse_for filters app commands"),
            }
        }
        apply_submitted_actions(
            engine.apply(EngineEvent::Input(line)),
            &mut submitted_line,
            index,
            ui,
            context,
            outbound,
            transcript,
        )?;
    }
    Ok((None, submitted_line))
}

fn apply_submitted_actions<S: Shell>(
    actions: impl IntoIterator<Item = EngineAction>,
    submitted_line: &mut SubmittedLine,
    index: usize,
    ui: &mut S,
    context: &mut ContextTracker,
    outbound: &mut Outbound,
    transcript: &mut Transcript,
) -> anyhow::Result<()> {
    for action in actions {
        if let EngineAction::SubmitInput(text) = &action {
            submitted_line.fragments[index]
                .expansions
                .push(SubmittedLineExpansion {
                    expanded_input: text.clone(),
                });
        }
        apply_engine_action(ui, context, action, outbound, transcript)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unflushed_submitted_line_keeps_fragments_and_discards_expansions() {
        let mut submitted_line = SubmittedLine {
            raw_input: "n;shoot".to_owned(),
            recalled_history: true,
            repeat_count: 2,
            fragments: vec![
                SubmittedLineFragment {
                    fragment: "n".to_owned(),
                    repeat_count: 1,
                    expansions: vec![SubmittedLineExpansion {
                        expanded_input: "n".to_owned(),
                    }],
                },
                SubmittedLineFragment {
                    fragment: "shoot".to_owned(),
                    repeat_count: 2,
                    expansions: vec![
                        SubmittedLineExpansion {
                            expanded_input: "shoot bear".to_owned(),
                        },
                        SubmittedLineExpansion {
                            expanded_input: "look".to_owned(),
                        },
                    ],
                },
            ],
        };

        discard_unflushed_expansions(&mut submitted_line);

        assert_eq!(submitted_line.raw_input, "n;shoot");
        assert!(submitted_line.recalled_history);
        assert_eq!(submitted_line.repeat_count, 2);
        assert_eq!(
            submitted_line
                .fragments
                .iter()
                .map(|fragment| (fragment.fragment.as_str(), fragment.repeat_count))
                .collect::<Vec<_>>(),
            [("n", 1), ("shoot", 2)]
        );
        assert!(
            submitted_line
                .fragments
                .iter()
                .all(|fragment| fragment.expansions.is_empty())
        );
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
        assert_eq!(
            Command::parse_for(CommandOwner::App, "/quit"),
            Some((Command::Quit, ""))
        );
        assert_eq!(Command::parse_for(CommandOwner::Engine, "/quit"), None);
    }
}
