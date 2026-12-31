use std::future::Future;
use std::path::PathBuf;

use halbarad_config::RuntimeConfig;
use halbarad_engine::{Engine, EngineAction, EngineEvent};
use halbarad_input::InputLine;
use halbarad_script::{PreparedPackageOperation, ScriptedEngine};
use halbarad_shell::{Notice, PromptEchoPolicy, Shell};
use halbarad_slash_commands::{Command, CommandOwner};
use halbarad_transcript::Transcript;
use halbarad_user_state::{
    ContextTracker, SubmittedLine, SubmittedLineExpansion, SubmittedLineFragment,
};

use super::actions::{Outbound, apply_engine_action};
use super::job::JobSlot;
use super::lifecycle::LifecycleSlot;
use super::notice::{
    already_connected_notice, apply_notice, busy_message, unknown_command_notice, usage_notice,
};
use super::outcome::ShellOutcome;
use super::session::SessionLifecycle;

#[allow(clippy::large_enum_variant)]
pub(crate) enum CommandCompletion {
    Packages(PreparedPackageOperation),
    Globals(Vec<EngineAction>),
    RenderTranscript(Result<PathBuf, String>),
}

pub(crate) enum JobCompletion {
    Actions(Vec<EngineAction>),
    Packages { actions: Vec<EngineAction> },
}

impl CommandCompletion {
    pub(crate) fn complete<E>(
        self,
        engine: &mut ScriptedEngine<E>,
        runtime_config: &mut RuntimeConfig,
    ) -> JobCompletion {
        match self {
            Self::Packages(prepared) => JobCompletion::Packages {
                actions: engine.apply_package_preparation(prepared, runtime_config),
            },
            Self::Globals(actions) => JobCompletion::Actions(actions),
            Self::RenderTranscript(result) => JobCompletion::Actions(vec![match result {
                Ok(path) => {
                    EngineAction::Notice(format!("Rendered transcript: {}", path.display()))
                }
                Err(error) => EngineAction::Error(error),
            }]),
        }
    }
}

pub(crate) fn start_command_job<F>(
    jobs: &mut JobSlot<CommandCompletion>,
    label: &str,
    work: F,
) -> Result<(), String>
where
    F: Future<Output = CommandCompletion> + Send + 'static,
{
    jobs.try_start(label, async move { Ok::<_, String>(work.await) })
        .map_err(|error| error.into_message())
}

pub(crate) fn start_command_job_actions<F>(
    jobs: &mut JobSlot<CommandCompletion>,
    label: &str,
    work: F,
) -> Vec<EngineAction>
where
    F: Future<Output = CommandCompletion> + Send + 'static,
{
    match start_command_job(jobs, label, work) {
        Ok(()) => Vec::new(),
        Err(message) => vec![EngineAction::Error(message)],
    }
}

pub(crate) fn usage_action(command: Command) -> EngineAction {
    EngineAction::Warning(format!("usage: {}", command.usage()))
}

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

fn job_busy_message(jobs: &JobSlot<CommandCompletion>) -> Option<String> {
    jobs.is_busy()
        .then(|| busy_message(jobs.active_label().unwrap_or("background command")))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn handle_submit<S: Shell>(
    ui: &mut S,
    context: &mut ContextTracker,
    session: &mut SessionLifecycle,
    jobs: &mut JobSlot<CommandCompletion>,
    lifecycle: &LifecycleSlot,
    input_line: InputLine,
    outbound: &mut Outbound,
    transcript: &mut Transcript,
) -> anyhow::Result<(Option<ShellOutcome>, SubmittedLine)> {
    let mut submitted_line = submitted_line_from_input_line(input_line);
    for index in 0..submitted_line.fragments.len() {
        let line = submitted_line.fragments[index].fragment.clone();
        if let Some((command, args)) = Command::parse_for(CommandOwner::App, &line) {
            if !matches!(command, Command::Quit)
                && let Some(message) = job_busy_message(jobs)
            {
                apply_notice(ui, Notice::error(message), transcript)?;
                continue;
            }
            if matches!(command, Command::Connect | Command::Disconnect)
                && let Some(message) = lifecycle.busy_message()
            {
                apply_notice(ui, Notice::error(message), transcript)?;
                continue;
            }
            match command {
                Command::Connect => {
                    if session.is_connected() {
                        apply_notice(ui, already_connected_notice(session.endpoint()), transcript)?;
                        continue;
                    }
                    let target = (!args.is_empty()).then(|| args.to_owned());
                    return Ok((Some(ShellOutcome::Connect(target)), submitted_line));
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
                Command::Quit => {
                    if args.is_empty() {
                        return Ok((Some(ShellOutcome::Quit), submitted_line));
                    }
                    apply_notice(ui, usage_notice(Command::Quit), transcript)?;
                    continue;
                }
                Command::Globals | Command::Scripts => {
                    let actions = crate::script_commands::handle_script_command(
                        session.engine_mut(),
                        command,
                        args,
                        jobs,
                    );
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
                Command::Packages => {
                    let actions =
                        crate::package_commands::handle_packages(args, session.engine_mut(), jobs);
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
                Command::RenderTranscript => {
                    let actions =
                        crate::render_commands::handle_render_transcript(args, transcript, jobs);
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
                Command::Reset => {
                    if args.is_empty() {
                        let actions = match session.reset_script_vm() {
                            Ok(actions) => actions,
                            Err(error) => {
                                tracing::error!(%error, "script VM reset failed");
                                vec![EngineAction::Error(format!("reset failed: {error:#}"))]
                            }
                        };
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
                    apply_notice(ui, usage_notice(Command::Reset), transcript)?;
                    continue;
                }
                Command::Password => unreachable!("parse_for filters app commands"),
            }
        } else if Command::parse_for(CommandOwner::Engine, &line).is_some() {
            if let Some(message) = job_busy_message(jobs) {
                apply_notice(ui, Notice::error(message), transcript)?;
                continue;
            }
        } else if line.starts_with('/') {
            apply_notice(ui, unknown_command_notice(&line), transcript)?;
            continue;
        }
        apply_submitted_actions(
            session.engine_mut().apply(EngineEvent::Input(line)),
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
    use std::collections::BTreeMap;
    use std::io;

    use halbarad_engine::TelnetEngine;
    use halbarad_input::InputLineFragment;
    use halbarad_protocol::TerminalSize;
    use halbarad_shell::{ShellAction, ShellError, ShellInput};

    use super::*;

    struct RecordingShell {
        notices: Vec<String>,
    }

    impl Shell for RecordingShell {
        type InputEvent = String;

        fn open(
            _endpoint: &str,
            _config: RuntimeConfig,
            _resize_replay_lines: usize,
            _notifications: halbarad_config::NotificationWhen,
            _completion: halbarad_input::CompletionConfig,
            _transcript: &mut Transcript,
        ) -> Result<Self, ShellError> {
            unreachable!("tests drive handle_submit directly")
        }

        fn apply_config(&mut self, _config: RuntimeConfig) -> Result<(), ShellError> {
            Ok(())
        }

        fn reset_session(
            &mut self,
            _endpoint: &str,
            _transcript: &mut Transcript,
        ) -> Result<(), ShellError> {
            Ok(())
        }

        fn clear_history(&mut self) {}

        fn restore_history(&mut self, _entries: Vec<String>) {}

        async fn next_input(&mut self) -> Option<io::Result<Self::InputEvent>> {
            std::future::pending().await
        }

        fn apply_action(
            &mut self,
            action: ShellAction,
            _transcript: &mut Transcript,
        ) -> Result<(), ShellError> {
            if let ShellAction::Notice(notice) = action {
                self.notices.push(notice.text);
            }
            Ok(())
        }

        fn render(
            &mut self,
            _transcript: &mut Transcript,
        ) -> Result<(usize, TerminalSize, halbarad_shell::FrameTimings), ShellError> {
            Ok((
                0,
                TerminalSize { cols: 80, rows: 24 },
                halbarad_shell::FrameTimings::default(),
            ))
        }

        fn handle_input(
            &mut self,
            _event: Self::InputEvent,
            _transcript: &mut Transcript,
        ) -> Result<ShellInput, ShellError> {
            unreachable!("tests construct InputLine directly")
        }

        fn finish(&mut self, _transcript: &mut Transcript) -> Result<(), ShellError> {
            Ok(())
        }

        fn set_prompt_echo(&mut self, _policy: PromptEchoPolicy) {}

        fn shell_var_names(&self) -> &[String] {
            &[]
        }

        fn set_shell_vars(&mut self, _values: BTreeMap<String, String>) -> bool {
            false
        }

        fn tick_busy(&mut self) -> bool {
            false
        }

        fn finish_submit(&mut self, _input_submitted: bool) {}
    }

    fn test_environment() -> (
        RecordingShell,
        ContextTracker,
        SessionLifecycle,
        Outbound,
        Transcript,
    ) {
        let engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        (
            RecordingShell {
                notices: Vec::new(),
            },
            ContextTracker::disconnected(),
            SessionLifecycle::new(engine, None),
            Outbound::default(),
            Transcript::default(),
        )
    }

    fn input_line(fragments: &[&str]) -> InputLine {
        InputLine {
            raw_input: fragments.join("; "),
            recalled_history: false,
            repeat_count: 1,
            fragments: fragments
                .iter()
                .map(|fragment| InputLineFragment {
                    fragment: (*fragment).to_owned(),
                    repeat_count: 1,
                })
                .collect(),
        }
    }

    fn busy_jobs() -> (JobSlot<CommandCompletion>, tokio::sync::oneshot::Sender<()>) {
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        let mut jobs = JobSlot::<CommandCompletion>::new();
        jobs.try_start("package operation", async move {
            let _ = release_rx.await;
            Err::<CommandCompletion, String>("released".to_owned())
        })
        .unwrap();
        (jobs, release_tx)
    }

    #[test]
    fn app_commands_parse_from_the_shared_registry() {
        assert_eq!(
            Command::parse_for(CommandOwner::App, "/config shell.toml"),
            None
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

    #[tokio::test]
    async fn busy_job_refuses_commands_except_quit() {
        let (mut shell, mut context, mut session, mut outbound, mut transcript) =
            test_environment();
        let (mut jobs, release) = busy_jobs();

        for line in [
            "/packages list",
            "/packages add-local /tmp/pkg",
            "/scripts list",
            "/scripts load /tmp/script.luau",
            "/scripts reload /tmp/script.luau",
            "/globals list",
            "/globals show mume_state",
            "/globals export mume_state /tmp/state.json",
            "/render-transcript",
            "/reset",
            "/connect host:1",
            "/password",
        ] {
            let (outcome, _) = handle_submit(
                &mut shell,
                &mut context,
                &mut session,
                &mut jobs,
                &LifecycleSlot::new(),
                input_line(&[line]),
                &mut outbound,
                &mut transcript,
            )
            .unwrap();
            assert!(outcome.is_none());
        }
        assert_eq!(shell.notices.len(), 12);
        assert!(shell.notices.iter().all(|notice| {
            notice == "package operation is still in progress; wait for it to finish"
        }));

        let (outcome, _) = handle_submit(
            &mut shell,
            &mut context,
            &mut session,
            &mut jobs,
            &LifecycleSlot::new(),
            input_line(&["/quit"]),
            &mut outbound,
            &mut transcript,
        )
        .unwrap();
        assert!(matches!(outcome, Some(ShellOutcome::Quit)));

        release.send(()).unwrap();
        assert!(jobs.completion().await.is_err());
    }

    #[tokio::test]
    async fn unknown_slash_command_warns_and_is_not_submitted() {
        let (mut shell, mut context, mut session, mut outbound, mut transcript) =
            test_environment();
        let mut jobs = JobSlot::<CommandCompletion>::new();

        let (outcome, _) = handle_submit(
            &mut shell,
            &mut context,
            &mut session,
            &mut jobs,
            &LifecycleSlot::new(),
            input_line(&["/bogus arg", "look"]),
            &mut outbound,
            &mut transcript,
        )
        .unwrap();

        assert!(outcome.is_none());
        assert_eq!(shell.notices, ["unknown command: /bogus"]);
        assert_eq!(outbound.inputs, ["look"]);
    }

    #[tokio::test]
    async fn pending_lifecycle_gates_only_connect_and_disconnect() {
        let (mut shell, mut context, mut session, mut outbound, mut transcript) =
            test_environment();
        let mut jobs = JobSlot::<CommandCompletion>::new();
        let mut lifecycle = LifecycleSlot::new();
        lifecycle.start(
            "connecting to host:1",
            std::future::pending::<ShellOutcome>(),
        );

        for line in ["/connect host:2", "/disconnect"] {
            let (outcome, _) = handle_submit(
                &mut shell,
                &mut context,
                &mut session,
                &mut jobs,
                &lifecycle,
                input_line(&[line]),
                &mut outbound,
                &mut transcript,
            )
            .unwrap();
            assert!(outcome.is_none());
        }
        assert_eq!(shell.notices.len(), 2);
        assert!(shell.notices.iter().all(|notice| {
            notice == "connecting to host:1 is still in progress; wait for it to finish"
        }));

        for (line, expected) in [
            ("/scripts", "no scripts loaded"),
            ("/globals list", "no globals"),
            ("/reset", "Reset: script VM cleared"),
        ] {
            let (outcome, _) = handle_submit(
                &mut shell,
                &mut context,
                &mut session,
                &mut jobs,
                &lifecycle,
                input_line(&[line]),
                &mut outbound,
                &mut transcript,
            )
            .unwrap();
            assert!(outcome.is_none());
            assert_eq!(shell.notices.last().map(String::as_str), Some(expected));
        }

        let (outcome, _) = handle_submit(
            &mut shell,
            &mut context,
            &mut session,
            &mut jobs,
            &lifecycle,
            input_line(&["/quit"]),
            &mut outbound,
            &mut transcript,
        )
        .unwrap();
        assert!(matches!(outcome, Some(ShellOutcome::Quit)));
    }

    #[tokio::test]
    async fn compound_line_dispatches_fragments_with_job_busy_gate() {
        let (mut shell, mut context, mut session, mut outbound, mut transcript) =
            test_environment();
        let mut jobs = JobSlot::<CommandCompletion>::new();

        let (outcome, _) = handle_submit(
            &mut shell,
            &mut context,
            &mut session,
            &mut jobs,
            &LifecycleSlot::new(),
            input_line(&["marker", "/packages info dev"]),
            &mut outbound,
            &mut transcript,
        )
        .unwrap();
        assert!(outcome.is_none());
        assert!(jobs.is_busy());
        assert!(jobs.completion().await.is_ok());

        let (mut shell, mut context, mut session, mut outbound, mut transcript) =
            test_environment();
        let mut jobs = JobSlot::<CommandCompletion>::new();
        let (outcome, _) = handle_submit(
            &mut shell,
            &mut context,
            &mut session,
            &mut jobs,
            &LifecycleSlot::new(),
            input_line(&["/packages info dev", "/scripts list"]),
            &mut outbound,
            &mut transcript,
        )
        .unwrap();
        assert!(outcome.is_none());
        assert_eq!(shell.notices.len(), 1);
        assert_eq!(
            shell.notices[0],
            "package operation is still in progress; wait for it to finish"
        );
        assert!(jobs.completion().await.is_ok());
    }
}
