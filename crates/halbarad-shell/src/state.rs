pub(super) mod input;
mod vars;
mod view;

use std::collections::BTreeMap;
use std::error::Error;

use halbarad_config::{InputAction, KeyContext, NotificationWhen, RuntimeConfig};
use halbarad_input::{CompletionConfig, CompletionHint, InputSyntax};
use halbarad_text::split_lines;
use halbarad_transcript::{Annotation, LineKind, Transcript, TranscriptLine};
use halbarad_tui::DockView;

use crate::actions::ShellAction;
use crate::prompt_echo::PromptEchoPolicy;
use crate::text::{is_visually_blank, transcript_line};

use super::config::variable_names;
use super::notification::{NotificationOutcome, NotificationState};
use super::prompt::LivePrompt;
use input::{InputOutcome, InputState};
use vars::ShellVars;
use view::{AppStatus, ViewState};

const COMPLETION_LIMIT: usize = 8;

pub(super) struct ShellState {
    endpoint: String,
    config: RuntimeConfig,
    notifications: NotificationWhen,
    completion: CompletionConfig,
    pub(super) input: InputState,
    pub(super) view: ViewState,
    pending_prompt: Option<LivePrompt>,
    notification: NotificationState,
    shell_vars: ShellVars,
    context_annotations: BTreeMap<String, Annotation>,
}

impl ShellState {
    pub(super) fn new(
        endpoint: &str,
        config: RuntimeConfig,
        resize_replay_lines: usize,
        notifications: NotificationWhen,
        completion: CompletionConfig,
    ) -> Result<Self, Box<dyn Error + Send + Sync>> {
        let shell_vars = ShellVars::new(&config);
        let mut state = Self {
            endpoint: endpoint.to_owned(),
            input: InputState::new(),
            view: ViewState::new(endpoint, &config, resize_replay_lines)?,
            pending_prompt: None,
            notification: NotificationState::default(),
            shell_vars,
            context_annotations: BTreeMap::new(),
            config,
            notifications,
            completion,
        };
        state.reload_completion();
        state.refresh_title();
        Ok(state)
    }

    pub(super) fn apply_config(
        &mut self,
        config: RuntimeConfig,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        self.shell_vars.set_names(variable_names(&config));
        if config.help != self.config.help {
            self.view.help.set_lines(config.help.clone());
        }
        self.config = config;
        self.reload_completion();
        if !self.input.model.is_empty() {
            self.refresh_completion_preview();
        }
        self.refresh_title();
        Ok(())
    }

    fn reload_completion(&mut self) {
        let syntax = self.input_syntax();
        self.input
            .model
            .reload_completion(&syntax, self.config.completions.iter().map(String::as_str));
    }

    pub(super) fn clear_history(&mut self) {
        self.input.model.clear_history();
        self.reload_completion();
        if !self.input.model.is_empty() {
            self.refresh_completion_preview();
        }
    }

    pub(super) fn restore_history(&mut self, entries: Vec<String>) {
        let syntax = self.input_syntax();
        self.input.model.restore_history(
            entries,
            &syntax,
            self.config.completions.iter().map(String::as_str),
        );
        if !self.input.model.is_empty() {
            self.refresh_completion_preview();
        }
    }

    pub(super) fn reset_session(
        &mut self,
        endpoint: &str,
        transcript: &mut Transcript,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        self.flush_pending_output(transcript)?;

        self.input.reset_session();
        self.pending_prompt = None;
        self.context_annotations.clear();
        self.view.reset_session(endpoint);
        self.endpoint = endpoint.to_owned();
        self.refresh_title();
        let banner = self.banner_text();
        self.push_text(&banner, LineKind::ClientBanner, transcript)?;
        Ok(())
    }

    pub(super) fn apply(
        &mut self,
        action: ShellAction,
        transcript: &mut Transcript,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        tracing::trace!(?action, "shell action");
        match action {
            ShellAction::ServerPrompt(prompt) => self.input.prompt.receive(prompt),
            ShellAction::ServerLine { line, annotations } => {
                if !self.input.prompt.is_committed(line.generation) {
                    let mut combined = self.ambient_annotations_for(&line.text);
                    combined.extend(annotations);
                    self.push_line(line.text, combined, LineKind::ServerOutput, transcript)?;
                }
            }
            ShellAction::ClearPrompt => self.input.prompt.clear(),
            ShellAction::Readiness(ready) => {
                if self.view.ready != ready {
                    self.view.ready = ready;
                    self.view.busy_frame = 0;
                    self.view.busy_ticks = 0;
                }
            }
            ShellAction::Secret(true) => {
                if self.input.secret {
                    return Ok(());
                }
                self.input.model.reset_transient();
                self.input.secret = true;
                self.input.model.set_sensitive(true);
                self.view.status = AppStatus::SecretInput;
            }
            ShellAction::Secret(false) => {
                if !self.input.secret {
                    return Ok(());
                }
                self.end_secret_input();
            }
            ShellAction::CharacterMode(enabled) => {
                self.input.character_mode = enabled;
                self.input.model.reset_transient();
                if enabled {
                    let was_secret = self.input.secret;
                    self.clear_secret_input();
                    if was_secret || matches!(self.view.status, AppStatus::SecretInput) {
                        self.view.status = AppStatus::Connection;
                    }
                }
            }
            ShellAction::ScriptOutput(chunk) => self.apply_script_output(&chunk, transcript)?,
            ShellAction::EngineOutput(text) => {
                self.push_text(&text, LineKind::ServerOutput, transcript)?;
            }
            ShellAction::Notice(notice) => {
                self.commit_prepared_lines(transcript, notice.transcript_lines())?;
            }
            ShellAction::ReplaceHints(hints) => {
                let hints = self.filter_hints(hints);
                self.input.model.replace_hints(hints);
                self.refresh_completion_preview();
            }
            ShellAction::SetContextAnnotation(annotation) => {
                self.context_annotations
                    .insert(annotation.kind.clone(), annotation);
            }
            ShellAction::ClearContextAnnotation(kind) => {
                self.context_annotations.remove(&kind);
            }
            ShellAction::ClearContextAnnotations => {
                self.context_annotations.clear();
            }
            ShellAction::Notify { title, body } => {
                match self
                    .notification
                    .prepare(self.notifications, title.as_deref(), &body)
                {
                    NotificationOutcome::Sequence(sequence) => {
                        if let Err(error) = self.view.renderer.write_osc(&sequence) {
                            tracing::warn!(%error, "notification write failed");
                        }
                    }
                    NotificationOutcome::Skipped(reason) => {
                        tracing::debug!(?reason, "notification skipped");
                    }
                }
            }
        }
        Ok(())
    }

    fn clear_secret_input(&mut self) {
        self.input.secret = false;
        self.input.model.reset_transient();
        self.input.model.set_sensitive(false);
    }

    pub(super) fn end_secret_input(&mut self) {
        self.clear_secret_input();
        self.view.status = AppStatus::SecretEnded;
    }

    pub(super) fn set_prompt_echo(&mut self, policy: PromptEchoPolicy) {
        self.input.prompt_echo = policy;
        self.view.status = AppStatus::PromptEcho(format!("prompt echo: {policy}"));
    }

    pub(super) fn apply_input_action(&mut self, action: InputAction) -> InputOutcome {
        use InputAction::*;

        if self.input.model.is_history_searching() {
            match action {
                Quit => return InputOutcome::Quit,
                Submit | InsertNewline => {
                    self.input.model.accept_history_search();
                    return InputOutcome::Continue;
                }
                Escape => {
                    self.input.model.cancel_history_search();
                    return InputOutcome::Continue;
                }
                HistorySearch => {
                    self.input.model.search_next();
                    return InputOutcome::Continue;
                }
                InsertChar(ch) => {
                    self.input.model.search_push(ch);
                    return InputOutcome::Continue;
                }
                Backspace => {
                    self.input.model.search_backspace();
                    return InputOutcome::Continue;
                }
                ToggleHelp => {
                    self.view.help.toggle();
                    return InputOutcome::Continue;
                }
                HelpPageUp => {
                    self.view.help.scroll_up(5);
                    return InputOutcome::Continue;
                }
                HelpPageDown => {
                    self.view.help.scroll_down(5);
                    return InputOutcome::Continue;
                }
                _ => {
                    self.input.model.accept_history_search();
                }
            }
        }

        if !matches!(action, Tab | TabPrevious | Escape) {
            self.input.model.clear_completion();
        }

        match action {
            Quit => return InputOutcome::Quit,
            Submit => {
                self.input.model.prepare_submit();
                return InputOutcome::Submit;
            }
            ToggleHelp => self.view.help.toggle(),
            HelpPageUp => self.view.help.scroll_up(5),
            HelpPageDown => self.view.help.scroll_down(5),
            MoveHome => self.input.model.edit(|composer| composer.move_home()),
            MoveHomeSelecting => self
                .input
                .model
                .edit(|composer| composer.move_home_selecting()),
            MoveEnd => self.input.model.edit(|composer| composer.move_end()),
            MoveEndSelecting => self
                .input
                .model
                .edit(|composer| composer.move_end_selecting()),
            MoveLeft => {
                self.input.model.edit(|composer| composer.move_left());
            }
            MoveLeftSelecting => {
                self.input
                    .model
                    .edit(|composer| composer.move_left_selecting());
            }
            MoveRight => {
                self.input.model.edit(|composer| composer.move_right());
            }
            MoveRightSelecting => {
                self.input
                    .model
                    .edit(|composer| composer.move_right_selecting());
            }
            MoveWordLeft => self.input.model.edit(|composer| composer.move_word_left()),
            MoveWordLeftSelecting => self
                .input
                .model
                .edit(|composer| composer.move_word_left_selecting()),
            MoveWordRight => self.input.model.edit(|composer| composer.move_word_right()),
            MoveWordRightSelecting => self
                .input
                .model
                .edit(|composer| composer.move_word_right_selecting()),
            MoveUp => self.input.model.move_up(),
            MoveUpSelecting => {
                self.input
                    .model
                    .edit(|composer| composer.move_up_selecting());
            }
            MoveDown => self.input.model.move_down(),
            MoveDownSelecting => {
                self.input
                    .model
                    .edit(|composer| composer.move_down_selecting());
            }
            HistoryPrevious => self.input.model.recall_previous(),
            HistoryNext => self.input.model.recall_next(),
            HistorySearch => self.input.model.start_history_search(),
            Tab => {
                let syntax = self.input_syntax();
                self.input.model.tab(&syntax, COMPLETION_LIMIT);
            }
            TabPrevious => {
                let syntax = self.input_syntax();
                self.input.model.tab_previous(&syntax, COMPLETION_LIMIT);
            }
            DeleteWordLeft => {
                self.input
                    .model
                    .edit(|composer| composer.delete_word_left());
            }
            DeleteWordRight => {
                self.input
                    .model
                    .edit(|composer| composer.delete_word_right());
            }
            DeleteToStart => {
                self.input.model.edit(|composer| composer.delete_to_start());
            }
            DeleteToEnd => {
                self.input.model.edit(|composer| composer.delete_to_end());
            }
            Undo => {
                self.input.model.edit(|composer| composer.undo());
            }
            Redo => {
                self.input.model.edit(|composer| composer.redo());
            }
            InsertNewline => self.input.model.edit(|composer| composer.insert_char('\n')),
            InsertChar(ch) => self.input.model.edit(|composer| composer.insert_char(ch)),
            Backspace => {
                self.input.model.edit(|composer| composer.backspace());
            }
            Delete => {
                self.input.model.edit(|composer| composer.delete());
            }
            Escape => {
                let syntax = self.input_syntax();
                if self.input.model.cancel_completion(&syntax) {
                } else if self.input.secret {
                    self.clear_secret_input();
                    self.view.status = AppStatus::SecretCancelled;
                } else if self.input.model.has_selection() {
                    self.input.model.clear_selection();
                } else {
                    self.input.model.clear();
                }
            }
        }
        self.input.model.clear_recall_if_empty();
        if !matches!(
            action,
            Tab | TabPrevious | Escape | ToggleHelp | HelpPageUp | HelpPageDown
        ) {
            self.refresh_completion_preview();
        }
        InputOutcome::Continue
    }

    pub(super) fn refresh_completion_preview(&mut self) {
        let syntax = self.input_syntax();
        self.input
            .refresh_preview(&syntax, self.completion, COMPLETION_LIMIT);
    }

    fn filter_hints(&self, hints: Vec<CompletionHint>) -> Vec<CompletionHint> {
        let delimiter = self.config.compound_delimiter;
        hints
            .into_iter()
            .filter(|hint| {
                let empty = hint.text.is_empty();
                let invalid = empty
                    || hint.text.chars().any(char::is_whitespace)
                    || hint.text.contains(delimiter);
                if invalid && !empty {
                    tracing::warn!(
                        token = %hint.text,
                        "ignoring invalid completion hint"
                    );
                }
                !invalid
            })
            .collect()
    }

    pub(super) fn refresh_preview_after_paste(&mut self, text: &str) {
        self.input.model.paste(text);
        self.refresh_completion_preview();
    }

    /// Flush any partial script output through the normal transcript commit path.
    pub(super) fn flush_pending_output(
        &mut self,
        transcript: &mut Transcript,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let remaining = self.view.script_output.finish();
        if !remaining.is_empty() {
            let lines = remaining
                .into_iter()
                .map(|text| transcript_line(text, LineKind::ScriptOutput))
                .collect();
            self.commit_prepared_lines(transcript, lines)?;
        }
        Ok(())
    }

    pub(super) fn tick_busy(&mut self) -> bool {
        self.view.tick_busy(&self.config.dock.input.busy_leader)
    }

    pub(super) fn set_focus(&mut self, focused: bool) {
        self.notification.set_focus(focused);
    }

    pub(super) fn note_keypress(&mut self) {
        self.notification.note_keypress();
    }

    fn apply_script_output(
        &mut self,
        chunk: &str,
        transcript: &mut Transcript,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        self.view.script_output.push_chunk(chunk);
        let complete = self.view.script_output.take_complete();
        if !complete.is_empty() {
            let lines = complete
                .into_iter()
                .map(|text| transcript_line(text, LineKind::ScriptOutput))
                .collect();
            self.commit_prepared_lines(transcript, lines)?;
        }
        Ok(())
    }

    /// Split multi-line text into logical lines and commit it.
    pub(super) fn push_text(
        &mut self,
        text: &str,
        kind: LineKind,
        transcript: &mut Transcript,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let lines = split_lines(text)
            .into_iter()
            .map(|line| transcript_line(line, kind))
            .collect::<Vec<_>>();
        self.commit_prepared_lines(transcript, lines)
    }

    pub(super) fn current_context_annotations(&self) -> Vec<Annotation> {
        self.context_annotations.values().cloned().collect()
    }

    pub(super) fn ambient_annotations_for(&self, text: &str) -> Vec<Annotation> {
        if is_visually_blank(text) {
            Vec::new()
        } else {
            self.current_context_annotations()
        }
    }

    /// Commit one complete logical line, including an empty line.
    pub(super) fn push_line(
        &mut self,
        line: String,
        annotations: Vec<Annotation>,
        kind: LineKind,
        transcript: &mut Transcript,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let line = transcript_line(line, kind).with_annotations(annotations);
        self.commit_prepared_lines(transcript, vec![line])
    }

    fn commit_prepared_lines(
        &mut self,
        transcript: &mut Transcript,
        lines: Vec<TranscriptLine>,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        if lines.is_empty() {
            return Ok(());
        }
        transcript.commit(lines)?;
        Ok(())
    }

    pub(super) fn take_echo_prompt(&mut self) -> Option<LivePrompt> {
        self.input.prompt.take()
    }

    pub(super) fn restore_prompt(&mut self, prompt: LivePrompt) {
        self.input.prompt.restore(prompt);
    }

    pub(super) fn finish_submit(&mut self, input_submitted: bool) {
        let prompt = self.pending_prompt.take();
        // Local-only input never reached the server, so its prompt is still live.
        if !input_submitted && let Some(prompt) = prompt {
            self.restore_prompt(prompt);
        }
    }

    pub(super) fn stash_prompt(&mut self, prompt: Option<LivePrompt>) {
        self.pending_prompt = prompt;
    }

    pub(super) fn echo_prompt(
        &mut self,
        prompt: &LivePrompt,
        transcript: &mut Transcript,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        if self.input.prompt_echo != PromptEchoPolicy::Off {
            self.push_text(&prompt.text, LineKind::ServerPromptEcho, transcript)?;
        }
        Ok(())
    }

    pub(super) fn refresh_title(&mut self) {
        self.view.refresh_title(
            &self.config,
            &self.endpoint,
            &self.input,
            self.shell_vars.values(),
        );
    }

    pub(super) fn refresh_bound_title(&mut self) {
        if self.config.shell_bindings.title.is_empty() {
            return;
        }
        self.refresh_title();
    }

    pub(super) fn compound_delimiter(&self) -> char {
        self.config.compound_delimiter
    }

    fn input_syntax(&self) -> InputSyntax {
        InputSyntax::new(self.config.compound_delimiter)
    }

    pub(super) fn transcript_leader(&self) -> String {
        self.view.transcript_leader(
            &self.endpoint,
            &self.input,
            &self.config,
            self.shell_vars.values(),
        )
    }

    pub(super) fn input_action(
        &self,
        code: halbarad_tui::KeyCode,
        modifiers: halbarad_tui::KeyModifiers,
        context: KeyContext,
    ) -> Option<InputAction> {
        self.config.keymap.input_action(code, modifiers, context)
    }

    pub(super) fn banner_text(&self) -> String {
        self.view.banner_text(
            &self.endpoint,
            &self.input,
            &self.config,
            self.shell_vars.values(),
        )
    }

    pub(super) fn shell_var_names(&self) -> &[String] {
        self.shell_vars.names()
    }

    pub(super) fn set_shell_vars(&mut self, values: BTreeMap<String, String>) -> bool {
        self.shell_vars.update(values)
    }

    pub(super) fn compose(&mut self) -> DockView {
        self.view.compose(
            &self.input,
            &self.endpoint,
            &self.config,
            self.shell_vars.values(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notice::Notice;
    use halbarad_protocol::ServerPrompt;
    use halbarad_transcript::{LineId, NoticeLevel, Timestamp};

    #[test]
    fn script_output_and_server_lines_commit_logical_lines() {
        let mut state = ShellState::new(
            "a:1",
            RuntimeConfig::default(),
            5_000,
            halbarad_config::NotificationWhen::Background,
            CompletionConfig::default(),
        )
        .unwrap();
        let mut transcript = Transcript::default();
        state
            .apply(
                ShellAction::ScriptOutput("alpha\n".to_owned()),
                &mut transcript,
            )
            .unwrap();
        state
            .apply(ShellAction::ScriptOutput(String::new()), &mut transcript)
            .unwrap();
        state
            .apply(
                ShellAction::ScriptOutput("beta\n\ngamma\n".to_owned()),
                &mut transcript,
            )
            .unwrap();
        state
            .apply(
                ShellAction::ScriptOutput("frag".to_owned()),
                &mut transcript,
            )
            .unwrap();
        assert_eq!(state.view.script_output.partial(), "frag");
        assert_eq!(
            transcript
                .lines()
                .map(TranscriptLine::text)
                .collect::<Vec<_>>(),
            ["alpha", "beta", "", "gamma"]
        );
        assert!(transcript.lines().all(|line| {
            line.kind() == LineKind::ScriptOutput
                && line.id().is_some()
                && line.timestamp().is_some()
        }));

        state
            .apply(
                ShellAction::ScriptOutput("ment\n".to_owned()),
                &mut transcript,
            )
            .unwrap();
        state
            .apply(ShellAction::ScriptOutput("\n".to_owned()), &mut transcript)
            .unwrap();
        state
            .apply(
                ShellAction::ServerLine {
                    line: halbarad_protocol::ServerLine {
                        text: String::new(),
                        generation: 1,
                    },
                    annotations: Vec::new(),
                },
                &mut transcript,
            )
            .unwrap();

        assert_eq!(
            transcript
                .lines()
                .map(TranscriptLine::text)
                .collect::<Vec<_>>(),
            ["alpha", "beta", "", "gamma", "fragment", "", ""]
        );
        assert_eq!(
            transcript.lines().last().map(TranscriptLine::kind),
            Some(LineKind::ServerOutput)
        );
    }

    #[test]
    fn engine_output_commits_complete_lines_immediately() {
        let mut state = ShellState::new(
            "a:1",
            RuntimeConfig::default(),
            5_000,
            halbarad_config::NotificationWhen::Background,
            CompletionConfig::default(),
        )
        .unwrap();
        let mut transcript = Transcript::default();
        state
            .apply(
                ShellAction::EngineOutput("single".to_owned()),
                &mut transcript,
            )
            .unwrap();
        state
            .apply(
                ShellAction::EngineOutput("two\nlines\n".to_owned()),
                &mut transcript,
            )
            .unwrap();

        assert_eq!(
            transcript
                .lines()
                .map(TranscriptLine::text)
                .collect::<Vec<_>>(),
            ["single", "two", "lines"]
        );
        assert!(
            transcript
                .lines()
                .all(|line| line.kind() == LineKind::ServerOutput)
        );
        assert_eq!(state.view.script_output.partial(), "");
    }

    #[test]
    fn server_line_annotations_commit_with_the_line() {
        let mut state = ShellState::new(
            "a:1",
            RuntimeConfig::default(),
            5_000,
            halbarad_config::NotificationWhen::Background,
            CompletionConfig::default(),
        )
        .unwrap();
        let mut transcript = Transcript::default();
        let annotation = Annotation {
            kind: "mume.trophy".to_owned(),
            text: Some("A wolf".to_owned()),
            value: None,
            render: Some(halbarad_transcript::AnnotationRender {
                format: "callout".to_owned(),
                text: Some("123 XP".to_owned()),
                value: None,
            }),
        };

        state
            .apply(
                ShellAction::ServerLine {
                    line: halbarad_protocol::ServerLine {
                        text: "A wolf is dead! R.I.P.".to_owned(),
                        generation: 1,
                    },
                    annotations: vec![annotation.clone()],
                },
                &mut transcript,
            )
            .unwrap();

        let line = transcript.lines().next().expect("bound line");
        assert_eq!(line.text(), "A wolf is dead! R.I.P.");
        assert_eq!(line.annotations(), &[annotation]);
    }

    #[test]
    fn ambient_context_annotations_attach_before_event_annotations() {
        let mut state = ShellState::new(
            "a:1",
            RuntimeConfig::default(),
            5_000,
            halbarad_config::NotificationWhen::Background,
            CompletionConfig::default(),
        )
        .unwrap();
        let mut transcript = Transcript::default();
        let context = Annotation {
            kind: "mume.room_id".to_owned(),
            text: None,
            value: Some(halbarad_transcript::AnnotationValue::Number(
                halbarad_transcript::AnnotationNumber::from_i64(42),
            )),
            render: None,
        };
        let event = Annotation {
            kind: "mume.trophy".to_owned(),
            text: Some("A wolf".to_owned()),
            value: None,
            render: Some(halbarad_transcript::AnnotationRender {
                format: "callout".to_owned(),
                text: Some("123 XP".to_owned()),
                value: None,
            }),
        };

        state
            .apply(
                ShellAction::SetContextAnnotation(context.clone()),
                &mut transcript,
            )
            .unwrap();
        state
            .apply(
                ShellAction::ServerLine {
                    line: halbarad_protocol::ServerLine {
                        text: "A wolf is dead! R.I.P.".to_owned(),
                        generation: 1,
                    },
                    annotations: vec![event.clone()],
                },
                &mut transcript,
            )
            .unwrap();
        let line = transcript.lines().next().expect("bound line");
        assert_eq!(line.annotations(), &[context.clone(), event]);

        state
            .apply(
                ShellAction::ClearContextAnnotation("mume.room_id".to_owned()),
                &mut transcript,
            )
            .unwrap();
        state
            .apply(
                ShellAction::ServerLine {
                    line: halbarad_protocol::ServerLine {
                        text: "After clear".to_owned(),
                        generation: 1,
                    },
                    annotations: Vec::new(),
                },
                &mut transcript,
            )
            .unwrap();
        assert!(
            transcript
                .lines()
                .last()
                .expect("last line")
                .annotations()
                .is_empty()
        );

        state
            .apply(ShellAction::SetContextAnnotation(context), &mut transcript)
            .unwrap();
        state
            .apply(ShellAction::ClearContextAnnotations, &mut transcript)
            .unwrap();
        state
            .apply(
                ShellAction::ServerLine {
                    line: halbarad_protocol::ServerLine {
                        text: "After clear all".to_owned(),
                        generation: 1,
                    },
                    annotations: Vec::new(),
                },
                &mut transcript,
            )
            .unwrap();
        assert!(
            transcript
                .lines()
                .last()
                .expect("last line")
                .annotations()
                .is_empty()
        );
    }

    #[test]
    fn ambient_context_annotations_skip_visually_blank_server_lines() {
        let mut state = ShellState::new(
            "a:1",
            RuntimeConfig::default(),
            5_000,
            halbarad_config::NotificationWhen::Background,
            CompletionConfig::default(),
        )
        .unwrap();
        let mut transcript = Transcript::default();
        let context = Annotation {
            kind: "mume.room_id".to_owned(),
            text: None,
            value: Some(halbarad_transcript::AnnotationValue::Number(
                halbarad_transcript::AnnotationNumber::from_i64(42),
            )),
            render: None,
        };
        let event = Annotation {
            kind: "test.event".to_owned(),
            text: None,
            value: None,
            render: None,
        };
        state
            .apply(
                ShellAction::SetContextAnnotation(context.clone()),
                &mut transcript,
            )
            .unwrap();

        state
            .apply(
                ShellAction::ServerLine {
                    line: halbarad_protocol::ServerLine {
                        text: String::new(),
                        generation: 1,
                    },
                    annotations: vec![event.clone()],
                },
                &mut transcript,
            )
            .unwrap();
        let blank = transcript.lines().last().expect("blank line");
        assert_eq!(blank.text(), "");
        assert_eq!(blank.annotations(), &[event]);

        state
            .apply(
                ShellAction::ServerLine {
                    line: halbarad_protocol::ServerLine {
                        text: "\x1b[31m\x1b[0m \t".to_owned(),
                        generation: 1,
                    },
                    annotations: Vec::new(),
                },
                &mut transcript,
            )
            .unwrap();
        assert!(
            transcript
                .lines()
                .last()
                .expect("styled blank line")
                .annotations()
                .is_empty()
        );

        state
            .apply(
                ShellAction::ServerLine {
                    line: halbarad_protocol::ServerLine {
                        text: "Visible line".to_owned(),
                        generation: 1,
                    },
                    annotations: Vec::new(),
                },
                &mut transcript,
            )
            .unwrap();
        assert_eq!(
            transcript
                .lines()
                .last()
                .expect("visible line")
                .annotations(),
            &[context]
        );
    }

    #[test]
    fn notice_commits_immediately_with_level_and_kind() {
        let mut state = ShellState::new(
            "a:1",
            RuntimeConfig::default(),
            5_000,
            halbarad_config::NotificationWhen::Background,
            CompletionConfig::default(),
        )
        .unwrap();
        let mut transcript = Transcript::default();

        state
            .apply(
                ShellAction::Notice(Notice::warning("careful")),
                &mut transcript,
            )
            .unwrap();

        let lines = transcript.lines().collect::<Vec<_>>();
        assert_eq!(lines.len(), 1);
        assert_eq!(
            lines[0].kind(),
            LineKind::ClientNotice {
                level: NoticeLevel::Warning
            }
        );
        assert_eq!(lines[0].text(), "\x1b[33mcareful\x1b[0m");
        assert_eq!(lines[0].id().map(LineId::get), Some(1));
        assert!(lines[0].timestamp().is_some());

        state
            .apply(
                ShellAction::ServerLine {
                    line: halbarad_protocol::ServerLine {
                        text: "server".to_owned(),
                        generation: 1,
                    },
                    annotations: Vec::new(),
                },
                &mut transcript,
            )
            .unwrap();

        let lines = transcript.lines().collect::<Vec<_>>();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[1].kind(), LineKind::ServerOutput);
        assert_eq!(lines[1].text(), "server");
        assert_eq!(lines[1].id().map(LineId::get), Some(2));
        assert!(lines.iter().all(|line| line.timestamp().is_some()));
    }

    #[test]
    fn notice_commits_immediately_and_script_partial_stamps_at_flush() {
        let mut state = ShellState::new(
            "a:1",
            RuntimeConfig::default(),
            5_000,
            halbarad_config::NotificationWhen::Background,
            CompletionConfig::default(),
        )
        .unwrap();
        let mut transcript = Transcript::default();

        state
            .apply(
                ShellAction::Notice(Notice::info("immediate")),
                &mut transcript,
            )
            .unwrap();
        let notice_timestamp = transcript
            .lines()
            .next()
            .and_then(TranscriptLine::timestamp)
            .expect("bound notice timestamp")
            .unix_millis();

        state
            .apply(
                ShellAction::ScriptOutput("partial".to_owned()),
                &mut transcript,
            )
            .unwrap();
        assert_eq!(transcript.lines().count(), 1);

        let before = Timestamp::now().unix_millis();
        state.flush_pending_output(&mut transcript).unwrap();
        let after = Timestamp::now().unix_millis();

        let lines = transcript.lines().collect::<Vec<_>>();
        assert_eq!(lines.len(), 2);
        assert_eq!(
            lines[0].kind(),
            LineKind::ClientNotice {
                level: NoticeLevel::Info
            }
        );
        assert_eq!(lines[1].kind(), LineKind::ScriptOutput);
        assert_eq!(lines[1].text(), "partial");
        assert!(notice_timestamp <= before);
        let partial_timestamp = lines[1]
            .timestamp()
            .expect("bound script timestamp")
            .unix_millis();
        assert!(partial_timestamp >= before && partial_timestamp <= after);
    }

    #[test]
    fn reset_session_commits_banner_and_preserves_existing_transcript() {
        let mut state = ShellState::new(
            "a:1",
            RuntimeConfig::default(),
            5_000,
            halbarad_config::NotificationWhen::Background,
            CompletionConfig::default(),
        )
        .unwrap();
        let mut transcript = Transcript::default();
        state
            .apply(
                ShellAction::ServerLine {
                    line: halbarad_protocol::ServerLine {
                        text: "before reset".to_owned(),
                        generation: 1,
                    },
                    annotations: Vec::new(),
                },
                &mut transcript,
            )
            .unwrap();

        state.reset_session("b:2", &mut transcript).unwrap();

        let lines = transcript.lines().collect::<Vec<_>>();
        assert_eq!(lines[0].text(), "before reset");
        assert_eq!(lines[0].kind(), LineKind::ServerOutput);
        let banner = &lines[1..];
        assert_eq!(banner.len(), 3);
        assert!(
            banner
                .iter()
                .all(|line| line.kind() == LineKind::ClientBanner && line.id().is_some())
        );
        assert_eq!(
            banner.iter().map(|line| line.text()).collect::<Vec<_>>(),
            [
                "Halbarad shell",
                "Connection: b:2",
                "F1 help; Ctrl-C quits."
            ]
        );
    }

    #[test]
    fn replace_hints_filters_invalid_tokens_and_refreshes_preview() {
        let mut state = ShellState::new(
            "a:1",
            RuntimeConfig::default(),
            5_000,
            halbarad_config::NotificationWhen::Background,
            CompletionConfig::default(),
        )
        .unwrap();
        let mut transcript = Transcript::default();
        state.input.model.set_text("open st");
        state
            .apply(
                ShellAction::ReplaceHints(vec![
                    CompletionHint {
                        text: "stonedoor".to_owned(),
                        scope: halbarad_input::CompletionScope::Commands(vec!["open".to_owned()]),
                    },
                    CompletionHint {
                        text: "bad;door".to_owned(),
                        scope: halbarad_input::CompletionScope::Any,
                    },
                    CompletionHint {
                        text: "bad door".to_owned(),
                        scope: halbarad_input::CompletionScope::Any,
                    },
                    CompletionHint {
                        text: String::new(),
                        scope: halbarad_input::CompletionScope::Any,
                    },
                ]),
                &mut transcript,
            )
            .unwrap();
        let completion = state.input.model.completion().unwrap();
        assert_eq!(completion.candidates().len(), 1);
        assert_eq!(completion.candidates()[0].text, "stonedoor");
    }

    #[test]
    fn reset_session_clears_completion_hints() {
        let mut state = ShellState::new(
            "a:1",
            RuntimeConfig::default(),
            5_000,
            halbarad_config::NotificationWhen::Background,
            CompletionConfig::default(),
        )
        .unwrap();
        let mut transcript = Transcript::default();
        state.input.model.set_text("hi");
        state
            .apply(
                ShellAction::ReplaceHints(vec![CompletionHint {
                    text: "hiddensla".to_owned(),
                    scope: halbarad_input::CompletionScope::Any,
                }]),
                &mut transcript,
            )
            .unwrap();
        assert!(state.input.model.completion().is_some());

        state
            .reset_session("disconnected", &mut transcript)
            .unwrap();
        state.input.model.set_text("hi");
        state.refresh_completion_preview();
        assert!(state.input.model.completion().is_none());
    }

    #[test]
    fn restore_history_preserves_completion_preview_for_current_input() {
        let config = RuntimeConfig {
            completions: vec!["/prompt-echo".to_owned()],
            ..RuntimeConfig::default()
        };
        let mut state = ShellState::new(
            "a:1",
            config,
            5_000,
            halbarad_config::NotificationWhen::Background,
            CompletionConfig::default(),
        )
        .unwrap();
        state.input.model.set_text("/pro");
        state.refresh_completion_preview();
        assert!(state.input.model.completion().is_some());

        state.restore_history(Vec::new());

        assert_eq!(state.input.model.text(), "/pro");
        assert!(state.input.model.completion().is_some());
    }

    #[test]
    fn clear_history_drops_both_layers_and_rebuilds_completion() {
        let mut state = ShellState::new(
            "a:1",
            RuntimeConfig::default(),
            5_000,
            halbarad_config::NotificationWhen::Background,
            CompletionConfig::default(),
        )
        .unwrap();
        let syntax = InputSyntax::new(';');
        state
            .input
            .model
            .restore_history(["old".to_owned()], &syntax, std::iter::empty());
        state.input.model.record_history("live", &syntax);

        state.clear_history();

        assert!(state.input.model.history_entries().next().is_none());
        state.input.model.set_text("liv");
        state.apply_input_action(InputAction::Tab);
        assert_eq!(state.input.model.text(), "liv");
    }

    #[test]
    fn apply_config_preserves_session_state_and_updates_config() {
        let mut old = RuntimeConfig::default();
        old.dock.layout.rows[0].left = "${old} ${keep}".to_owned();
        let mut state = ShellState::new(
            "a:1",
            old,
            5_000,
            halbarad_config::NotificationWhen::Background,
            CompletionConfig::default(),
        )
        .unwrap();
        state.set_shell_vars(BTreeMap::from([
            ("old".to_owned(), "1".to_owned()),
            ("keep".to_owned(), "2".to_owned()),
        ]));
        state
            .input
            .model
            .record_history("earlier", &InputSyntax::new(';'));
        state.input.prompt_echo = PromptEchoPolicy::Off;
        state.input.prompt.receive(ServerPrompt {
            text: "HP>".to_owned(),
            generation: 1,
        });
        state.view.help.open();
        state.view.help.scroll_down(10);

        let mut new = RuntimeConfig::default();
        new.dock.layout.rows[0].left = "${keep} ${newvar}".to_owned();
        new.help = vec!["replacement".to_owned()];
        new.completions = vec!["local".to_owned()];
        new.banner = "New banner".to_owned();
        state.input.model.set_text("loc");

        state.apply_config(new).unwrap();

        assert_eq!(state.config.banner, "New banner");
        assert_eq!(state.shell_var_names(), ["keep", "newvar"]);
        assert_eq!(state.banner_text(), "New banner");
        assert_eq!(
            state.shell_vars.values().get("keep").map(String::as_str),
            Some("2")
        );
        assert!(!state.shell_vars.values().contains_key("old"));
        assert!(!state.shell_vars.values().contains_key("newvar"));
        assert!(state.view.help.is_open());
        assert_eq!(state.view.help.scroll(), 0);
        assert_eq!(state.input.model.text(), "loc");
        assert_eq!(state.input.prompt.text(), Some("HP>"));
        assert_eq!(state.input.prompt_echo, PromptEchoPolicy::Off);
        assert_eq!(
            state.input.model.history_entries().collect::<Vec<_>>(),
            ["earlier"]
        );
        assert!(state.input.model.completion().is_some());
    }

    #[test]
    fn replay_window_is_fixed_at_shell_creation() {
        let config = RuntimeConfig::default();
        let mut state = ShellState::new(
            "a:1",
            config.clone(),
            1,
            halbarad_config::NotificationWhen::Background,
            CompletionConfig::default(),
        )
        .unwrap();
        assert_eq!(state.view.renderer.resize_replay_lines(), 1);

        state.apply_config(config).unwrap();
        assert_eq!(state.view.renderer.resize_replay_lines(), 1);
    }

    #[test]
    fn character_mode_clears_masked_secret_status() {
        let mut state = ShellState::new(
            "a:1",
            RuntimeConfig::default(),
            5_000,
            halbarad_config::NotificationWhen::Background,
            CompletionConfig::default(),
        )
        .unwrap();
        let mut transcript = Transcript::default();

        state
            .apply(ShellAction::Secret(true), &mut transcript)
            .unwrap();
        assert_eq!(state.view.status_text(), "password input (masked)");

        state
            .apply(ShellAction::CharacterMode(true), &mut transcript)
            .unwrap();
        assert!(!state.input.secret);
        assert!(state.input.character_mode);
        assert_eq!(state.view.status_text(), "connected: a:1");
    }

    #[test]
    fn reset_session_clears_connection_state_and_keeps_history() {
        let mut state = ShellState::new(
            "a:1",
            RuntimeConfig::default(),
            5_000,
            halbarad_config::NotificationWhen::Background,
            CompletionConfig::default(),
        )
        .unwrap();
        let mut transcript = Transcript::default();
        state.input.model.set_text("draft");
        state.input.secret = true;
        state.input.character_mode = true;
        state
            .input
            .model
            .record_history("earlier", &InputSyntax::new(';'));
        state.input.prompt.receive(ServerPrompt {
            text: "HP>".to_owned(),
            generation: 1,
        });
        state.pending_prompt = Some(LivePrompt {
            text: "pending>".to_owned(),
            generation: 2,
        });
        state.view.script_output.push_chunk("partial");
        state.view.ready = false;
        state.view.busy_frame = 3;
        state.view.busy_ticks = 7;

        state
            .reset_session("disconnected", &mut transcript)
            .unwrap();

        assert_eq!(state.endpoint, "disconnected");
        assert_eq!(state.view.status_text(), "disconnected");
        assert_eq!(state.input.model.text(), "");
        assert!(!state.input.secret);
        assert!(!state.input.character_mode);
        assert!(state.input.model.completion().is_none());
        assert_eq!(state.input.prompt.text(), None);
        assert!(state.pending_prompt.is_none());
        assert_eq!(state.view.script_output.partial(), "");
        assert!(state.view.ready);
        assert_eq!(state.view.busy_frame, 0);
        assert_eq!(state.view.busy_ticks, 0);
        assert_eq!(
            state.input.model.history_entries().collect::<Vec<_>>(),
            ["earlier"]
        );
        assert!(!state.input.model.is_history_navigating());
    }

    #[test]
    fn delimiter_change_relearns_history_with_new_syntax() {
        let mut state = ShellState::new(
            "a:1",
            RuntimeConfig::default(),
            5_000,
            halbarad_config::NotificationWhen::Background,
            CompletionConfig::default(),
        )
        .unwrap();
        state
            .input
            .model
            .record_history("n|sh|flee", &InputSyntax::new(';'));

        let config = RuntimeConfig {
            compound_delimiter: '|',
            ..RuntimeConfig::default()
        };
        state.apply_config(config).unwrap();

        state.input.model.set_text("n|sh|fle");
        state.apply_input_action(InputAction::Tab);
        assert_eq!(state.input.model.text(), "n|sh|flee");
    }

    #[test]
    fn completion_uses_configured_compound_delimiter() {
        let config = RuntimeConfig {
            compound_delimiter: '|',
            ..RuntimeConfig::default()
        };
        let mut state = ShellState::new(
            "a:1",
            config,
            5_000,
            halbarad_config::NotificationWhen::Background,
            CompletionConfig::default(),
        )
        .unwrap();
        state
            .input
            .model
            .record_history("n|sh|flee", &InputSyntax::new('|'));
        state.input.model.set_text("n|sh|fle");

        state.apply_input_action(InputAction::Tab);

        assert_eq!(state.input.model.text(), "n|sh|flee");
    }

    #[test]
    fn reverse_search_enter_accepts_without_submitting_and_escape_cancels() {
        let mut state = ShellState::new(
            "a:1",
            RuntimeConfig::default(),
            5_000,
            halbarad_config::NotificationWhen::Background,
            CompletionConfig::default(),
        )
        .unwrap();
        let syntax = InputSyntax::new(';');
        state.input.model.record_history("look north", &syntax);
        state.input.model.record_history("look south", &syntax);
        state.input.model.set_text("draft");

        assert_eq!(
            state.apply_input_action(InputAction::HistorySearch),
            InputOutcome::Continue
        );
        assert!(state.input.model.is_history_searching());
        state.apply_input_action(InputAction::InsertChar('n'));
        assert_eq!(state.input.model.history_search_query(), Some("n"));
        assert_eq!(state.input.mode(), "search");
        assert_eq!(
            state.apply_input_action(InputAction::Escape),
            InputOutcome::Continue
        );
        assert!(!state.input.model.is_history_searching());
        assert_eq!(state.input.model.text(), "draft");
        assert_eq!(state.input.mode(), "line");

        state.apply_input_action(InputAction::HistorySearch);
        state.apply_input_action(InputAction::InsertChar('n'));
        assert_eq!(
            state.apply_input_action(InputAction::Submit),
            InputOutcome::Continue
        );
        assert!(!state.input.model.is_history_searching());
        assert_eq!(state.input.model.text(), "look north");
    }
}
