use std::error::Error;

use crate::prompt_echo::PromptEchoPolicy;

use super::prompt::LivePrompt;
use super::state::ShellState;

/// Result of one submitted shell input.
pub enum ShellInput {
    None,
    Submit(Vec<String>),
    /// Send a raw outbound line without command or engine dispatch.
    SendLine(String),
    SecretInput(String),
    SendBytes(Vec<u8>),
    Quit,
}

pub(super) fn submit(state: &mut ShellState) -> Result<ShellInput, Box<dyn Error>> {
    if state.input.secret {
        return submit_secret(state);
    }
    submit_line(state)
}

fn submit_secret(state: &mut ShellState) -> Result<ShellInput, Box<dyn Error>> {
    let password = state.input.composer.take();
    state.input.composer.set_sensitive(false);
    state.input.secret = false;

    if let Some(prompt) = state.take_echo_prompt() {
        state.echo_prompt(&prompt)?;
    }
    Ok(ShellInput::SecretInput(password))
}

fn submit_line(state: &mut ShellState) -> Result<ShellInput, Box<dyn Error>> {
    let transcript_leader = state.transcript_leader();
    let line = state.input.composer.take();
    let prompt = state.take_echo_prompt();
    if line.is_empty() {
        if let Some(prompt) = &prompt {
            state.echo_prompt(prompt)?;
        }
        return Ok(ShellInput::SendLine(String::new()));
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
    state.stash_prompt(prompt);

    let commands = split_compound_input(&line, state.compound_delimiter());
    Ok(ShellInput::Submit(commands))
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

    fn prompt_state() -> ShellState {
        let mut state = ShellState::new("test:1", crate::ShellConfig::default(), false).unwrap();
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
    fn local_only_input_restores_the_prompt_after_finish_submit() {
        let mut state = prompt_state();
        state.input.composer.set_text("kills");

        let input = submit(&mut state).unwrap();
        assert!(matches!(input, ShellInput::Submit(_)));
        assert_eq!(state.input.prompt.text(), None);

        state.finish_submit(false);
        assert_eq!(state.input.prompt.text(), Some("HP: 100>"));
    }

    #[test]
    fn empty_submit_sends_a_raw_line_without_engine_dispatch() {
        let mut state = prompt_state();

        let input = submit(&mut state).unwrap();
        assert!(matches!(input, ShellInput::SendLine(line) if line.is_empty()));
        assert_eq!(state.input.prompt.text(), None);
    }

    #[test]
    fn server_input_does_not_restore_the_prompt_after_finish_submit() {
        let mut state = prompt_state();
        state.input.composer.set_text("look");

        let input = submit(&mut state).unwrap();
        assert!(matches!(input, ShellInput::Submit(_)));
        state.finish_submit(true);
        assert_eq!(state.input.prompt.text(), None);
    }
}
