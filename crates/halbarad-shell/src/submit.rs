use std::error::Error;

use crate::prompt_echo::PromptEchoPolicy;

use super::prompt::LivePrompt;
use super::state::ShellState;

/// One trimmed fragment of a parsed input line and its repeat multiplicity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputLineFragment {
    pub fragment: String,
    pub repeat_count: u32,
}

/// One parsed non-empty input line captured from the shell composer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputLine {
    pub raw_input: String,
    pub recalled_history: bool,
    pub repeat_count: u32,
    pub fragments: Vec<InputLineFragment>,
}

/// Outcome of one terminal event handled by the shell.
pub enum ShellInput {
    /// Handled inside the shell; no action crosses into the app.
    Internal,
    /// Empty composer submit: send one bare outbound line without engine dispatch.
    Empty,
    /// Completed non-empty composer line.
    Line(InputLine),
    /// Completed masked secret submission.
    Secret(String),
    /// Send raw character-at-a-time bytes unchanged.
    Bytes(Vec<u8>),
    /// Local terminal interrupt request (for example Ctrl-C), distinct from
    /// `/quit` or an engine quit.
    Interrupted,
}

pub(super) fn submit(state: &mut ShellState) -> Result<ShellInput, Box<dyn Error + Send + Sync>> {
    if state.input.secret {
        return submit_secret(state);
    }
    submit_line(state)
}

fn submit_secret(state: &mut ShellState) -> Result<ShellInput, Box<dyn Error + Send + Sync>> {
    let password = state.input.composer.take();
    state.end_secret_input();

    if let Some(prompt) = state.take_echo_prompt() {
        state.echo_prompt(&prompt)?;
    }
    Ok(ShellInput::Secret(password))
}

fn submit_line(state: &mut ShellState) -> Result<ShellInput, Box<dyn Error + Send + Sync>> {
    let recalled_history = state.input.take_history_recalled();
    let transcript_leader = state.transcript_leader();
    let line = state.input.composer.take();
    let prompt = state.take_echo_prompt();
    if line.is_empty() {
        if let Some(prompt) = &prompt {
            state.echo_prompt(prompt)?;
        }
        return Ok(ShellInput::Empty);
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

    let fragments = split_compound_input(&line, state.compound_delimiter())
        .into_iter()
        .map(|fragment| InputLineFragment {
            fragment,
            repeat_count: 1,
        })
        .collect();
    Ok(ShellInput::Line(InputLine {
        raw_input: line,
        recalled_history,
        repeat_count: 1,
        fragments,
    }))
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
        assert!(matches!(input, ShellInput::Line(_)));
        assert_eq!(state.input.prompt.text(), None);

        state.finish_submit(false);
        assert_eq!(state.input.prompt.text(), Some("HP: 100>"));
    }

    #[test]
    fn empty_submit_sends_a_raw_line_without_engine_dispatch() {
        let mut state = prompt_state();

        let input = submit(&mut state).unwrap();
        assert!(matches!(input, ShellInput::Empty));
        assert_eq!(state.input.prompt.text(), None);
    }

    #[test]
    fn server_input_does_not_restore_the_prompt_after_finish_submit() {
        let mut state = prompt_state();
        state.input.composer.set_text("look");

        let input = submit(&mut state).unwrap();
        assert!(matches!(input, ShellInput::Line(_)));
        state.finish_submit(true);
        assert_eq!(state.input.prompt.text(), None);
    }

    #[test]
    fn submit_carries_raw_fragments_and_recalled_history_flag() {
        let mut state = ShellState::new("test:1", crate::ShellConfig::default(), false).unwrap();
        state.input.history.record("look");
        state.apply_input_action(crate::keymap::InputAction::HistoryPrevious);
        state.input.composer.insert_char('!');

        let input = submit(&mut state).unwrap();
        let ShellInput::Line(submission) = input else {
            panic!("expected a normal submission");
        };
        assert_eq!(submission.raw_input, "look!");
        assert!(submission.recalled_history);
        assert_eq!(submission.repeat_count, 1);
        assert_eq!(
            submission.fragments,
            [InputLineFragment {
                fragment: "look!".to_owned(),
                repeat_count: 1,
            }]
        );
        assert!(!state.input.take_history_recalled());
    }

    #[test]
    fn compound_submit_keeps_trimmed_fragments_and_reset_recall_flag() {
        let mut state = ShellState::new("test:1", crate::ShellConfig::default(), false).unwrap();
        state.input.composer.set_text(" look; score ; ;say hi ");

        let input = submit(&mut state).unwrap();
        let ShellInput::Line(submission) = input else {
            panic!("expected a normal submission");
        };
        assert_eq!(submission.raw_input, " look; score ; ;say hi ");
        assert!(!submission.recalled_history);
        assert_eq!(
            submission
                .fragments
                .iter()
                .map(|fragment| fragment.fragment.as_str())
                .collect::<Vec<_>>(),
            ["look", "score", "say hi"]
        );
    }

    #[test]
    fn clearing_recalled_composer_without_submitting_resets_flag() {
        let mut state = ShellState::new("test:1", crate::ShellConfig::default(), false).unwrap();
        state.input.history.record("look");
        state.apply_input_action(crate::keymap::InputAction::HistoryPrevious);
        assert_eq!(state.input.composer.text(), "look");

        state.apply_input_action(crate::keymap::InputAction::Escape);
        assert_eq!(state.input.composer.text(), "");
        assert!(!state.input.take_history_recalled());
    }

    #[test]
    fn returning_to_unrecalled_draft_clears_recall_flag() {
        let mut state = ShellState::new("test:1", crate::ShellConfig::default(), false).unwrap();
        state.input.history.record("look");
        state.input.composer.set_text("draft");
        state.apply_input_action(crate::keymap::InputAction::HistoryPrevious);
        assert_eq!(state.input.composer.text(), "look");
        state.apply_input_action(crate::keymap::InputAction::HistoryNext);
        assert_eq!(state.input.composer.text(), "draft");

        let input = submit(&mut state).unwrap();
        let ShellInput::Line(submission) = input else {
            panic!("expected a normal submission");
        };
        assert_eq!(submission.raw_input, "draft");
        assert!(!submission.recalled_history);
    }

    #[test]
    fn returning_to_recalled_draft_preserves_recall_flag() {
        let mut state = ShellState::new("test:1", crate::ShellConfig::default(), false).unwrap();
        state.input.history.record("look");
        state.apply_input_action(crate::keymap::InputAction::HistoryPrevious);
        state.input.composer.insert_char('!');
        state.input.history.reset_navigation();

        state.apply_input_action(crate::keymap::InputAction::HistoryPrevious);
        assert_eq!(state.input.composer.text(), "look");
        state.apply_input_action(crate::keymap::InputAction::HistoryNext);
        assert_eq!(state.input.composer.text(), "look!");

        let input = submit(&mut state).unwrap();
        let ShellInput::Line(submission) = input else {
            panic!("expected a normal submission");
        };
        assert_eq!(submission.raw_input, "look!");
        assert!(submission.recalled_history);
    }
}
