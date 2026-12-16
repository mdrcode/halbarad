use std::path::PathBuf;

use halbarad_command::{Command, CommandOwner};
use halbarad_engine::{EngineAction, EngineEvent, MudEngine, TelnetEngine};
use halbarad_script::ScriptedMudEngine;
use halbarad_shell::{InputLine, MudShell, Notice, PromptEchoPolicy};
use halbarad_user_state::{
    ContextTracker, SubmittedLine, SubmittedLineExpansion, SubmittedLineFragment,
};

use super::actions::{ActionOutcome, Outbound, apply_engine_action};
use super::connection::{ConnectionSlot, normalize_endpoint};
use super::notice::{apply_notice, usage_notice};
use super::outcome::ShellOutcome;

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

pub(super) fn handle_submit<S: MudShell>(
    ui: &mut S,
    context: &mut ContextTracker,
    engine: &mut ScriptedMudEngine<TelnetEngine>,
    connection: &ConnectionSlot,

    endpoint: &str,
    input_line: InputLine,
    outbound: &mut Outbound,
) -> anyhow::Result<(Option<ShellOutcome>, SubmittedLine)> {
    let mut submitted_line = submitted_line_from_input_line(input_line);
    for index in 0..submitted_line.fragments.len() {
        let line = submitted_line.fragments[index].fragment.clone();
        if let Some((command, args)) = Command::parse_for(CommandOwner::App, &line) {
            match command {
                Command::Config => {
                    return Ok((
                        Some(ShellOutcome::ReloadConfig(if args.is_empty() {
                            None
                        } else {
                            Some(PathBuf::from(args))
                        })),
                        submitted_line,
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
                    let normalized = normalize_endpoint(args);
                    if connection.is_connected() && normalized == endpoint {
                        apply_notice(
                            ui,
                            Notice::info(format!("already connected to {normalized}")),
                        )?;
                        continue;
                    }
                    return Ok((Some(ShellOutcome::Connect(args.to_owned())), submitted_line));
                }
                Command::Disconnect => {
                    if args.is_empty() {
                        return Ok((Some(ShellOutcome::Disconnect), submitted_line));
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
        for action in engine.apply(EngineEvent::Input(line)) {
            if let EngineAction::SubmitInput(text) = &action {
                submitted_line.fragments[index]
                    .expansions
                    .push(SubmittedLineExpansion {
                        expanded_input: text.clone(),
                    });
            }
            if matches!(
                apply_engine_action(ui, context, action, outbound)?,
                ActionOutcome::Quit
            ) {
                return Ok((Some(ShellOutcome::Quit), submitted_line));
            }
        }
    }
    Ok((None, submitted_line))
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
    }
}
