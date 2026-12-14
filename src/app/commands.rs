use std::error::Error;
use std::path::PathBuf;

use halbarad::{
    Command, CommandOwner, EngineEvent, MudEngine, PromptEchoPolicy, ShellAction, StatusEvent,
    TerminalShell,
};

use super::AppEngine;
use super::ShellOutcome;
use super::connection::AppConnection;

pub(super) fn handle_submit(
    ui: &mut TerminalShell,
    engine: &mut AppEngine,
    connection: &AppConnection,
    endpoint: &str,
    commands: Vec<String>,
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
                        let message = if connection.is_connected() {
                            format!("already connected to {endpoint}")
                        } else {
                            format!("usage: {}", Command::Connect.usage())
                        };
                        if !ui.apply_action(ShellAction::Print(message))? {
                            return Ok(Some(ShellOutcome::Quit));
                        }
                        continue;
                    }
                    if connection.is_connected() && args == endpoint {
                        if !ui.apply_action(ShellAction::Print(format!(
                            "already connected to {args}"
                        )))? {
                            return Ok(Some(ShellOutcome::Quit));
                        }
                        continue;
                    }
                    return Ok(Some(ShellOutcome::Connect(args.to_owned())));
                }
                Command::Disconnect => {
                    if args.is_empty() {
                        return Ok(Some(ShellOutcome::Disconnect));
                    }
                    let usage = format!("usage: {}", Command::Disconnect.usage());
                    if !ui.apply_action(ShellAction::Status(StatusEvent::Text(usage)))? {
                        return Ok(Some(ShellOutcome::Quit));
                    }
                    continue;
                }
                Command::PromptEcho => {
                    match PromptEchoPolicy::parse(args) {
                        Some(policy) => ui.set_prompt_echo(policy),
                        None => {
                            let usage = format!("usage: {}", Command::PromptEcho.usage());
                            if !ui.apply_action(ShellAction::Status(StatusEvent::Text(usage)))? {
                                return Ok(Some(ShellOutcome::Quit));
                            }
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
            if !ui.apply_action(action)? {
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
