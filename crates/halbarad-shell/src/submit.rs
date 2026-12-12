use std::error::Error;

use zeroize::Zeroize;

use halbarad_engine::{EngineEvent, MudEngine, PromptEchoPolicy, ShellAction, StatusEvent};

use super::config::CONFIG_COMMAND;
use super::prompt::LivePrompt;
use super::state::ShellState;

pub(super) enum SubmitOutcome {
    None,
    Quit,
    Secret(String),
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
    let (prompt_echo, input_echo) = echo_plan(state.input.prompt_echo, prompt.as_ref(), &line);
    if let Some(prompt_echo) = prompt_echo {
        state.push_text(&prompt_echo)?;
    }
    state.push_text(&input_echo)?;

    for command in split_compound_input(&line, state.compound_delimiter()) {
        if let Some(path) = config_path(&command) {
            if path.is_empty() {
                let usage = format!("usage: {CONFIG_COMMAND} <path>");
                if !state.apply(ShellAction::Status(StatusEvent::Text(usage)))? {
                    return Ok(SubmitOutcome::Quit);
                }
                continue;
            }
            let message = match state.load_config(path) {
                Ok(message) => {
                    state.poll_shell_vars(engine);
                    message
                }
                Err(error) => format!("config failed: {error}"),
            };
            if !state.apply(ShellAction::Status(StatusEvent::Text(message)))? {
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
    Ok(SubmitOutcome::None)
}

fn config_path(line: &str) -> Option<&str> {
    let (name, args) = line.split_once(' ').unwrap_or((line, ""));
    (name == CONFIG_COMMAND).then(|| args.trim())
}

fn combine_prompt_input(prompt: &str, input: &str) -> String {
    let mut line = prompt.to_owned();
    if !line.chars().next_back().is_some_and(char::is_whitespace) {
        line.push(' ');
    }
    line.push_str(input);
    line
}

/// Fixed transcript marker. The configurable dock prompt must not leak into history.
const TRANSCRIPT_PROMPT: &str = "\x1b[36m>\x1b[0m ";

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
) -> (Option<String>, String) {
    let local = format!("{TRANSCRIPT_PROMPT}{input}");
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
        assert_eq!(config_path("/config shell.toml"), Some("shell.toml"));
        assert_eq!(config_path("/config a/b c.toml"), Some("a/b c.toml"));
        assert_eq!(config_path("/config"), Some(""));
        assert_eq!(config_path("/configuration shell.toml"), None);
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
            echo_plan(PromptEchoPolicy::Inline, Some(&prompt), "look"),
            (None, "HP: 100> look".to_owned())
        );
        assert_eq!(
            echo_plan(PromptEchoPolicy::Separate, Some(&prompt), "look"),
            (
                Some("HP: 100>".to_owned()),
                format!("{TRANSCRIPT_PROMPT}look")
            )
        );
        assert_eq!(
            echo_plan(PromptEchoPolicy::Off, Some(&prompt), "look"),
            (None, format!("{TRANSCRIPT_PROMPT}look"))
        );
        assert_eq!(
            echo_plan(PromptEchoPolicy::Inline, None, "look"),
            (None, format!("{TRANSCRIPT_PROMPT}look"))
        );
    }
}
