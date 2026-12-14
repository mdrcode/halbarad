use std::error::Error;
use std::path::PathBuf;

use zeroize::Zeroize;

use halbarad_engine::{EngineEvent, MudEngine, PromptEchoPolicy, ShellAction, StatusEvent};

use super::config::{CONFIG_COMMAND, CONNECT_COMMAND, DISCONNECT_COMMAND};
use super::prompt::LivePrompt;
use super::state::ShellState;

pub(super) enum SubmitOutcome {
    None,
    Quit,
    Secret(String),
    ReloadConfig(Option<PathBuf>),
    Connect(String),
    Disconnect,
}

pub(super) fn submit<E>(
    state: &mut ShellState,
    engine: &mut E,
) -> Result<SubmitOutcome, Box<dyn Error>>
where
    E: MudEngine<Event = EngineEvent, Action = ShellAction>,
{
    if state.input.secret {
        return submit_secret(state, engine);
    }
    submit_line(state, engine)
}

fn submit_secret<E>(state: &mut ShellState, engine: &mut E) -> Result<SubmitOutcome, Box<dyn Error>>
where
    E: MudEngine<Event = EngineEvent, Action = ShellAction>,
{
    let mut password = state.input.composer.take();
    state.input.composer.set_sensitive(false);
    state.input.secret = false;

    if let Some(prompt) = state.take_echo_prompt() {
        state.echo_prompt(&prompt)?;
    }
    let mut send_secret = false;
    for action in engine.apply(EngineEvent::SecretInput) {
        match action {
            ShellAction::SubmitSecret => send_secret = true,
            ShellAction::SubmitInput(_) => {}
            other => {
                if !state.apply(other)? {
                    password.zeroize();
                    return Ok(SubmitOutcome::Quit);
                }
            }
        }
    }
    if send_secret {
        state.display.status = "password sent".to_owned();
        Ok(SubmitOutcome::Secret(password))
    } else {
        password.zeroize();
        Ok(SubmitOutcome::None)
    }
}

fn submit_line<E>(state: &mut ShellState, engine: &mut E) -> Result<SubmitOutcome, Box<dyn Error>>
where
    E: MudEngine<Event = EngineEvent, Action = ShellAction>,
{
    let transcript_leader = state.transcript_leader();
    let line = state.input.composer.take();
    let prompt = state.take_echo_prompt();
    if line.is_empty() {
        if let Some(prompt) = &prompt {
            state.echo_prompt(prompt)?;
        }
        state.queue_input(String::new());
        return Ok(SubmitOutcome::None);
    }

    state.input.history.record(&line);
    let (prompt_echo, input_echo) = echo_plan(
        state.input.prompt_echo,
        prompt.as_ref(),
        &line,
        &transcript_leader,
    );
    if let Some(prompt_echo) = prompt_echo {
        state.push_text(&prompt_echo)?;
    }
    state.push_text(&input_echo)?;

    for command in split_compound_input(&line, state.compound_delimiter()) {
        if let Some(path) = command_arg(&command, CONFIG_COMMAND) {
            if path.is_empty() {
                return Ok(SubmitOutcome::ReloadConfig(None));
            }
            return Ok(SubmitOutcome::ReloadConfig(Some(PathBuf::from(path))));
        }
        if let Some(endpoint) = command_arg(&command, CONNECT_COMMAND) {
            if endpoint.is_empty() {
                let message = if state.is_connected() {
                    format!("already connected to {}", state.endpoint())
                } else {
                    format!("usage: {CONNECT_COMMAND} <endpoint>")
                };
                if !state.apply(ShellAction::Print(message))? {
                    return Ok(SubmitOutcome::Quit);
                }
                continue;
            }
            if state.is_connected() && endpoint == state.endpoint() {
                if !state.apply(ShellAction::Print(format!(
                    "already connected to {endpoint}"
                )))? {
                    return Ok(SubmitOutcome::Quit);
                }
                continue;
            }
            return Ok(SubmitOutcome::Connect(endpoint.to_owned()));
        }
        if let Some(args) = command_arg(&command, DISCONNECT_COMMAND) {
            if args.is_empty() {
                return Ok(SubmitOutcome::Disconnect);
            }
            let usage = format!("usage: {DISCONNECT_COMMAND}");
            if !state.apply(ShellAction::Status(StatusEvent::Text(usage)))? {
                return Ok(SubmitOutcome::Quit);
            }
            continue;
        }
        for action in engine.apply(EngineEvent::Input(command)) {
            if !state.apply(action)? {
                return Ok(SubmitOutcome::Quit);
            }
        }
    }
    // Local-only input never reached the server, so its prompt is still live.
    if !state.has_pending_input()
        && let Some(prompt) = prompt
    {
        state.restore_prompt(prompt);
    }
    Ok(SubmitOutcome::None)
}

fn command_arg<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    let (command, args) = line.split_once(' ').unwrap_or((line, ""));
    (command == name).then(|| args.trim())
}

fn combine_prompt_input(prompt: &str, input: &str) -> String {
    let mut line = prompt.to_owned();
    if !line.chars().next_back().is_some_and(char::is_whitespace) {
        line.push(' ');
    }
    line.push_str(input);
    line
}

fn split_compound_input(line: &str, delimiter: char) -> Vec<String> {
    if !line.contains(delimiter) {
        return vec![line.to_owned()];
    }
    line.split(delimiter)
        .map(str::trim)
        .filter(|command| !command.is_empty())
        .map(str::to_owned)
        .collect()
}

fn echo_plan(
    policy: PromptEchoPolicy,
    prompt: Option<&LivePrompt>,
    input: &str,
    leader: &str,
) -> (Option<String>, String) {
    let local = format!("{leader}{input}");
    match (policy, prompt) {
        (PromptEchoPolicy::Inline, Some(prompt)) => {
            (None, combine_prompt_input(&prompt.text, input))
        }
        (PromptEchoPolicy::Separate, Some(prompt)) => (Some(prompt.text.clone()), local),
        _ => (None, local),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_config_command() {
        assert_eq!(
            command_arg("/config shell.toml", CONFIG_COMMAND),
            Some("shell.toml")
        );
        assert_eq!(
            command_arg("/config a/b c.toml", CONFIG_COMMAND),
            Some("a/b c.toml")
        );
        assert_eq!(command_arg("/config", CONFIG_COMMAND), Some(""));
        assert_eq!(
            command_arg("/configuration shell.toml", CONFIG_COMMAND),
            None
        );
        assert_eq!(
            command_arg("/connect host:1", CONNECT_COMMAND),
            Some("host:1")
        );
        assert_eq!(command_arg("/disconnect", DISCONNECT_COMMAND), Some(""));
    }

    #[test]
    fn compound_input_splits_trimmed_nonempty_segments() {
        assert_eq!(
            split_compound_input("look; score ; ;say hi", ';'),
            ["look", "score", "say hi"]
        );
        assert_eq!(split_compound_input("say hi", ';'), ["say hi"]);
        assert!(split_compound_input(" ; ", ';').is_empty());
    }

    #[test]
    fn echo_policy_plans_inline_separate_and_off() {
        let prompt = LivePrompt {
            text: "HP: 100>".to_owned(),
            generation: 1,
        };
        assert_eq!(
            echo_plan(PromptEchoPolicy::Inline, Some(&prompt), "look", "> "),
            (None, "HP: 100> look".to_owned())
        );
        assert_eq!(
            echo_plan(PromptEchoPolicy::Separate, Some(&prompt), "look", "> "),
            (Some("HP: 100>".to_owned()), "> look".to_owned())
        );
        assert_eq!(
            echo_plan(PromptEchoPolicy::Off, Some(&prompt), "look", "> "),
            (None, "> look".to_owned())
        );
        assert_eq!(
            echo_plan(PromptEchoPolicy::Inline, None, "look", "> "),
            (None, "> look".to_owned())
        );
    }

    struct TestEngine;

    impl MudEngine for TestEngine {
        type Event = EngineEvent;
        type Action = ShellAction;

        fn apply(&mut self, event: Self::Event) -> Vec<Self::Action> {
            match event {
                EngineEvent::Input(line) if line == "look" => {
                    vec![ShellAction::SubmitInput(line)]
                }
                EngineEvent::Input(_) => vec![ShellAction::Print("local".to_owned())],
                _ => Vec::new(),
            }
        }
    }

    fn prompt_state() -> ShellState {
        let mut state =
            ShellState::new("test:1", crate::ShellConfig::default(), false, true).unwrap();
        state
            .input
            .prompt
            .receive(halbarad_connection::ServerPrompt {
                text: "HP: 100>".to_owned(),
                generation: 1,
            });
        state
    }

    #[test]
    fn local_only_input_restores_the_prompt() {
        let mut state = prompt_state();
        state.input.composer.set_text("kills");

        let outcome = submit(&mut state, &mut TestEngine).unwrap();

        assert!(matches!(outcome, SubmitOutcome::None));
        assert_eq!(state.input.prompt.text(), Some("HP: 100>"));
        assert!(!state.has_pending_input());
    }

    #[test]
    fn server_input_does_not_restore_the_prompt() {
        let mut state = prompt_state();
        state.input.composer.set_text("look");

        let outcome = submit(&mut state, &mut TestEngine).unwrap();

        assert!(matches!(outcome, SubmitOutcome::None));
        assert_eq!(state.input.prompt.text(), None);
        assert!(state.has_pending_input());
    }
}
