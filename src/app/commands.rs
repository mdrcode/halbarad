use std::error::Error;
use std::path::PathBuf;

use halbarad::{
    Command, CommandOwner, EngineEvent, MudEngine, Notice, PromptEchoPolicy, ShellAction,
    TerminalShell,
};

use super::AppEngine;
use super::ShellOutcome;
use super::actions::{ActionOutcome, Outbound, apply_engine_action};
use super::connection::AppConnection;

pub(super) fn handle_submit(
    ui: &mut TerminalShell,
    engine: &mut AppEngine,
    connection: &AppConnection,
    endpoint: &str,
    commands: Vec<String>,
    outbound: &mut Outbound,
) -> Result<Option<ShellOutcome>, Box<dyn Error>> {
    for line in commands {
        if let Some((command, args)) = Command::parse_for(CommandOwner::App, &line) {
            match command {
                Command::Config => {
                    return Ok(Some(ShellOutcome::ReloadConfig(if args.is_empty() {
                        None
                    } else {
                        Some(PathBuf::from(args))
                    })));
                }
                Command::Connect => {
                    if args.is_empty() {
                        if connection.is_connected() {
                            ui.apply_action(ShellAction::Notice(Notice::info(format!(
                                "already connected to {endpoint}"
                            ))))?;
                        } else {
                            ui.apply_action(ShellAction::Notice(Notice::warning(format!(
                                "usage: {}",
                                Command::Connect.usage()
                            ))))?;
                        }
                        continue;
                    }
                    if connection.is_connected() && args == endpoint {
                        ui.apply_action(ShellAction::Notice(Notice::info(format!(
                            "already connected to {args}"
                        ))))?;
                        continue;
                    }
                    return Ok(Some(ShellOutcome::Connect(args.to_owned())));
                }
                Command::Disconnect => {
                    if args.is_empty() {
                        return Ok(Some(ShellOutcome::Disconnect));
                    }
                    ui.apply_action(ShellAction::Notice(Notice::warning(format!(
                        "usage: {}",
                        Command::Disconnect.usage()
                    ))))?;
                    continue;
                }
                Command::PromptEcho => {
                    match PromptEchoPolicy::parse(args) {
                        Some(policy) => ui.set_prompt_echo(policy),
                        None => {
                            ui.apply_action(ShellAction::Notice(Notice::warning(format!(
                                "usage: {}",
                                Command::PromptEcho.usage()
                            ))))?;
                        }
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
            if matches!(
                apply_engine_action(ui, action, outbound)?,
                ActionOutcome::Quit
            ) {
                return Ok(Some(ShellOutcome::Quit));
            }
        }
    }
    Ok(None)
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
