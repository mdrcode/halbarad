use std::error::Error;

use halbarad_input::{InputLine, InputLineFragment, InputSyntax};
use halbarad_transcript::{LineKind, Transcript};

use crate::prompt_echo::PromptEchoPolicy;

use super::prompt::LivePrompt;
use super::state::ShellState;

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
    /// `/quit` or another app quit request.
    Interrupted,
}

pub(super) fn submit(
    state: &mut ShellState,
    transcript: &mut Transcript,
) -> Result<ShellInput, Box<dyn Error + Send + Sync>> {
    if state.input.secret {
        return submit_secret(state, transcript);
    }
    submit_line(state, transcript)
}

fn submit_secret(
    state: &mut ShellState,
    transcript: &mut Transcript,
) -> Result<ShellInput, Box<dyn Error + Send + Sync>> {
    let password = state.input.model.take();
    state.end_secret_input();

    if let Some(prompt) = state.take_echo_prompt() {
        state.echo_prompt(&prompt, transcript)?;
    }
    Ok(ShellInput::Secret(password))
}

fn submit_line(
    state: &mut ShellState,
    transcript: &mut Transcript,
) -> Result<ShellInput, Box<dyn Error + Send + Sync>> {
    let recalled_history = state.input.model.take_recalled_history();
    let transcript_leader = state.transcript_leader();
    let line = state.input.model.take();
    let prompt = state.take_echo_prompt();
    if line.is_empty() {
        if let Some(prompt) = &prompt {
            state.echo_prompt(prompt, transcript)?;
        }
        return Ok(ShellInput::Empty);
    }

    let syntax = InputSyntax::new(state.compound_delimiter());
    state.input.model.record_history(&line, &syntax);
    let (prompt_echo, input_echo) = echo_plan(
        state.input.prompt_echo,
        prompt.as_ref(),
        &line,
        &transcript_leader,
    );
    if let Some(prompt_echo) = prompt_echo {
        state.push_text(&prompt_echo, LineKind::ServerPromptEcho, transcript)?;
    }
    let annotations = state.ambient_annotations_for(&input_echo);
    state.push_line(input_echo, annotations, LineKind::UserInput, transcript)?;
    state.stash_prompt(prompt);

    let fragments = syntax
        .split_commands(&line)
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
    use crate::ShellAction;
    use halbarad_config::{InputAction, NotificationWhen, RuntimeConfig};
    use halbarad_transcript::{Annotation, AnnotationNumber, AnnotationValue, LineKind};

    fn submit_for_test(state: &mut ShellState) -> Result<ShellInput, Box<dyn Error + Send + Sync>> {
        let mut transcript = Transcript::default();
        submit(state, &mut transcript)
    }

    fn syntax() -> InputSyntax {
        InputSyntax::new(';')
    }

    #[test]
    fn context_annotations_attach_to_user_input_lines() {
        let mut state = prompt_state();
        let mut transcript = Transcript::default();
        let annotation = Annotation {
            kind: "mume.room_id".to_owned(),
            text: None,
            value: Some(AnnotationValue::Number(AnnotationNumber::from_i64(42))),
            render: None,
        };
        state
            .apply(
                ShellAction::SetContextAnnotation(annotation.clone()),
                &mut transcript,
            )
            .unwrap();
        state.input.model.set_text("north");

        let input = submit(&mut state, &mut transcript).unwrap();
        assert!(matches!(input, ShellInput::Line(_)));

        let lines = transcript.lines().collect::<Vec<_>>();
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].kind(), LineKind::UserInput);
        assert_eq!(lines[0].text(), "HP: 100> north");
        assert_eq!(lines[0].annotations(), &[annotation]);
    }

    #[test]
    fn inline_prompt_and_input_commit_as_one_user_input_line() {
        let mut state = prompt_state();
        let mut transcript = Transcript::default();
        state.input.model.set_text("look");

        let input = submit(&mut state, &mut transcript).unwrap();
        assert!(matches!(input, ShellInput::Line(_)));

        let lines = transcript.lines().collect::<Vec<_>>();
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].kind(), LineKind::UserInput);
        assert_eq!(lines[0].text(), "HP: 100> look");
    }

    #[test]
    fn separate_prompt_echo_and_input_commit_with_distinct_kinds() {
        let mut state = prompt_state();
        let mut transcript = Transcript::default();
        state.input.prompt_echo = PromptEchoPolicy::Separate;
        state.input.model.set_text("look");

        let input = submit(&mut state, &mut transcript).unwrap();
        assert!(matches!(input, ShellInput::Line(_)));

        let lines = transcript.lines().collect::<Vec<_>>();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].kind(), LineKind::ServerPromptEcho);
        assert_eq!(lines[0].text(), "HP: 100>");
        assert_eq!(lines[1].kind(), LineKind::UserInput);
        assert!(lines[1].text().ends_with("look"));
    }

    #[test]
    fn secret_submit_echoes_prompt_only_and_never_commits_secret_input() {
        let mut state = prompt_state();
        let mut transcript = Transcript::default();
        state.input.secret = true;
        state.input.model.set_text("hunter2");

        let input = submit(&mut state, &mut transcript).unwrap();
        assert!(matches!(input, ShellInput::Secret(password) if password == "hunter2"));

        let lines = transcript.lines().collect::<Vec<_>>();
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].kind(), LineKind::ServerPromptEcho);
        assert_eq!(lines[0].text(), "HP: 100>");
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
        let mut state = ShellState::new(
            "test:1",
            RuntimeConfig::default(),
            5_000,
            NotificationWhen::Background,
            halbarad_input::CompletionConfig::default(),
        )
        .unwrap();
        state.input.prompt.receive(halbarad_protocol::ServerPrompt {
            text: "HP: 100>".to_owned(),
            generation: 1,
        });
        state
    }

    #[test]
    fn local_only_input_restores_the_prompt_after_finish_submit() {
        let mut state = prompt_state();
        state.input.model.set_text("kills");

        let input = submit_for_test(&mut state).unwrap();
        assert!(matches!(input, ShellInput::Line(_)));
        assert_eq!(state.input.prompt.text(), None);

        state.finish_submit(false);
        assert_eq!(state.input.prompt.text(), Some("HP: 100>"));
    }

    #[test]
    fn empty_submit_sends_a_raw_line_without_engine_dispatch() {
        let mut state = prompt_state();

        let input = submit_for_test(&mut state).unwrap();
        assert!(matches!(input, ShellInput::Empty));
        assert_eq!(state.input.prompt.text(), None);
    }

    #[test]
    fn server_input_does_not_restore_the_prompt_after_finish_submit() {
        let mut state = prompt_state();
        state.input.model.set_text("look");

        let input = submit_for_test(&mut state).unwrap();
        assert!(matches!(input, ShellInput::Line(_)));
        state.finish_submit(true);
        assert_eq!(state.input.prompt.text(), None);
    }

    #[test]
    fn submit_carries_raw_fragments_and_recalled_history_flag() {
        let mut state = ShellState::new(
            "test:1",
            RuntimeConfig::default(),
            5_000,
            NotificationWhen::Background,
            halbarad_input::CompletionConfig::default(),
        )
        .unwrap();
        state.input.model.record_history("look", &syntax());
        state.apply_input_action(InputAction::HistoryPrevious);
        state.input.model.edit(|composer| composer.insert_char('!'));

        let input = submit_for_test(&mut state).unwrap();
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
        assert!(!state.input.model.take_recalled_history());
    }

    #[test]
    fn compound_submit_keeps_trimmed_fragments_and_reset_recall_flag() {
        let mut state = ShellState::new(
            "test:1",
            RuntimeConfig::default(),
            5_000,
            NotificationWhen::Background,
            halbarad_input::CompletionConfig::default(),
        )
        .unwrap();
        state.input.model.set_text(" look; score ; ;say hi ");

        let input = submit_for_test(&mut state).unwrap();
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
        let mut state = ShellState::new(
            "test:1",
            RuntimeConfig::default(),
            5_000,
            NotificationWhen::Background,
            halbarad_input::CompletionConfig::default(),
        )
        .unwrap();
        state.input.model.record_history("look", &syntax());
        state.apply_input_action(InputAction::HistoryPrevious);
        assert_eq!(state.input.model.text(), "look");

        state.apply_input_action(InputAction::Escape);
        assert_eq!(state.input.model.text(), "");
        assert!(!state.input.model.take_recalled_history());
    }

    #[test]
    fn returning_to_unrecalled_draft_clears_recall_flag() {
        let mut state = ShellState::new(
            "test:1",
            RuntimeConfig::default(),
            5_000,
            NotificationWhen::Background,
            halbarad_input::CompletionConfig::default(),
        )
        .unwrap();
        state.input.model.record_history("look", &syntax());
        state.input.model.set_text("draft");
        state.apply_input_action(InputAction::HistoryPrevious);
        assert_eq!(state.input.model.text(), "look");
        state.apply_input_action(InputAction::HistoryNext);
        assert_eq!(state.input.model.text(), "draft");

        let input = submit_for_test(&mut state).unwrap();
        let ShellInput::Line(submission) = input else {
            panic!("expected a normal submission");
        };
        assert_eq!(submission.raw_input, "draft");
        assert!(!submission.recalled_history);
    }

    #[test]
    fn returning_to_recalled_draft_preserves_recall_flag() {
        let mut state = ShellState::new(
            "test:1",
            RuntimeConfig::default(),
            5_000,
            NotificationWhen::Background,
            halbarad_input::CompletionConfig::default(),
        )
        .unwrap();
        state.input.model.record_history("look", &syntax());
        state.apply_input_action(InputAction::HistoryPrevious);
        state.input.model.edit(|composer| composer.insert_char('!'));

        state.apply_input_action(InputAction::HistoryPrevious);
        assert_eq!(state.input.model.text(), "look");
        state.apply_input_action(InputAction::HistoryNext);
        assert_eq!(state.input.model.text(), "look!");

        let input = submit_for_test(&mut state).unwrap();
        let ShellInput::Line(submission) = input else {
            panic!("expected a normal submission");
        };
        assert_eq!(submission.raw_input, "look!");
        assert!(submission.recalled_history);
    }
}
