use std::io;
use std::time::Duration;

use halbarad_engine::{Engine, EngineAction, EngineEvent};
use halbarad_package::PackageSettings;
use halbarad_protocol::ProtocolEvent;
use halbarad_shell::{Notice, Shell, ShellAction, ShellConfig, ShellInput};
use halbarad_transcript::Transcript;
use halbarad_user_state::{ContextTracker, SubmittedLine, UserContext};
use tokio::time::{MissedTickBehavior, interval};
use zeroize::{Zeroize, Zeroizing};

use super::actions::{Outbound, apply_engine_action};
use super::boxed_error;
use super::commands::{CommandCompletion, JobCompletion, handle_submit};
use super::connection::ConnectionSlot;
use super::history::HistoryCoordinator;
use super::job::JobSlot;
use super::latency::LatencyProbe;
use super::lifecycle::LifecycleSlot;
use super::notice::apply_notice;
use super::outcome::ShellOutcome;
use super::session::SessionLifecycle;

enum Wake<Input> {
    History(Option<Vec<String>>),
    Tick,
    Connection(Option<ProtocolEvent>),
    Job(Result<CommandCompletion, String>),
    Lifecycle(ShellOutcome),
    Input(Option<io::Result<Input>>),
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn run<S: Shell>(
    ui: &mut S,
    session: &mut SessionLifecycle,
    context: &mut ContextTracker,
    history: &mut HistoryCoordinator,
    jobs: &mut JobSlot<CommandCompletion>,
    lifecycle: &mut LifecycleSlot,
    pending_actions: &mut Vec<EngineAction>,
    transcript: &mut Transcript,
    shell_config: &mut ShellConfig,
) -> anyhow::Result<ShellOutcome> {
    let mut probe = LatencyProbe::default();
    let mut outbound = Outbound::default();
    let mut dirty = true;
    let mut running = true;
    let mut outcome = ShellOutcome::Quit;
    let mut reported_size = None;
    let mut ticker = interval(Duration::from_millis(25));
    ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);

    macro_rules! connection_try {
        ($expr:expr) => {
            match $expr {
                Ok(value) => value,
                Err(error) => {
                    tracing::warn!(%error, "connection write failed");
                    outcome = ShellOutcome::ConnectionLost;
                    break;
                }
            }
        };
    }

    while running {
        if !pending_actions.is_empty() {
            let actions = std::mem::take(pending_actions);
            apply_runtime_actions(ui, context, actions, &mut outbound, &mut dirty, transcript)?;
            if history.sync(ui, context.current()) {
                dirty = true;
            }
            let _ = connection_try!(flush_outbound(&mut outbound, session).await);
        }
        if let Some(warning) = history.take_warning() {
            apply_notice(ui, Notice::warning(warning), transcript)?;
            dirty = true;
        }
        if dirty {
            probe.begin_frame();
            let (rows, content_size) = ui.render(transcript).map_err(boxed_error)?;
            if reported_size != Some(content_size) {
                connection_try!(session.connection_mut().resize(content_size).await);
                reported_size = Some(content_size);
            }
            probe.finish_frame(rows);
            dirty = false;
        }

        let wake = {
            let connection = session.connection_mut();
            tokio::select! {
                loaded = history.wait_loaded() => Wake::History(loaded),
                event = ui.next_input() => Wake::Input(event),
                _ = ticker.tick() => Wake::Tick,
                event = connection.next_event() => Wake::Connection(event),
                result = jobs.completion() => Wake::Job(result),
                result = lifecycle.completion() => Wake::Lifecycle(result),
            }
        };

        match wake {
            Wake::History(loaded) => {
                if let Some(entries) = loaded {
                    ui.restore_history(entries);
                    dirty = true;
                }
            }
            Wake::Connection(Some(event)) => {
                probe.begin_server_event(&event);
                apply_runtime_actions(
                    ui,
                    context,
                    session.engine_mut().apply(EngineEvent::Connection(event)),
                    &mut outbound,
                    &mut dirty,
                    transcript,
                )?;
                if history.sync(ui, context.current()) {
                    dirty = true;
                }
                if !dirty {
                    probe.cancel_server_event();
                }
                let _ = connection_try!(flush_outbound(&mut outbound, session).await);
            }
            Wake::Connection(None) => {
                outcome = ShellOutcome::ConnectionLost;
                running = false;
            }
            Wake::Lifecycle(result) => {
                outcome = result;
                running = false;
            }
            Wake::Job(result) => {
                let completion = match result {
                    Ok(completion) => completion.complete(session.engine_mut()),
                    Err(error) => JobCompletion::Actions(vec![EngineAction::Error(format!(
                        "background command failed: {error}"
                    ))]),
                };
                let (actions, settings) = match completion {
                    JobCompletion::Actions(actions) => (actions, Vec::new()),
                    JobCompletion::Packages { actions, settings } => (actions, settings),
                };
                if !settings.is_empty() {
                    apply_package_settings(settings, shell_config, ui, session, transcript)?;
                    dirty = true;
                }
                apply_runtime_actions(ui, context, actions, &mut outbound, &mut dirty, transcript)?;
                if history.sync(ui, context.current()) {
                    dirty = true;
                }
                let _ = connection_try!(flush_outbound(&mut outbound, session).await);
            }
            Wake::Tick => {
                let elapsed_ms = session.elapsed_ms();
                apply_runtime_actions(
                    ui,
                    context,
                    session.engine_mut().apply(EngineEvent::Tick(elapsed_ms)),
                    &mut outbound,
                    &mut dirty,
                    transcript,
                )?;
                if history.sync(ui, context.current()) {
                    dirty = true;
                }
                let _ = connection_try!(flush_outbound(&mut outbound, session).await);
                if !ui.shell_var_names().is_empty() {
                    let values = session.engine().shell_vars(ui.shell_var_names());
                    if ui.set_shell_vars(values) {
                        dirty = true;
                    }
                }
                if ui.tick_busy() {
                    dirty = true;
                }
            }
            Wake::Input(Some(Ok(event))) => {
                let input = ui.handle_input(event, transcript).map_err(boxed_error)?;
                dirty = true;
                let mut secret_input = false;
                let mut pending_submitted_line: Option<(UserContext, SubmittedLine)> = None;
                match input {
                    ShellInput::Internal => {}
                    ShellInput::Interrupted => {
                        probe.cancel_submit();
                        running = false;
                    }
                    ShellInput::Bytes(bytes) => {
                        connection_try!(session.connection_mut().send_bytes(&bytes).await);
                    }
                    ShellInput::Empty => outbound.inputs.push(String::new()),
                    ShellInput::Secret(password) => {
                        let password = Zeroizing::new(password);
                        probe.begin_submit();
                        let mut send_secret = false;
                        for action in session.engine_mut().apply(EngineEvent::SecretInput) {
                            match action {
                                EngineAction::SubmitSecret => send_secret = true,
                                EngineAction::SubmitInput(_) => {}
                                other => apply_engine_action(
                                    ui,
                                    context,
                                    other,
                                    &mut outbound,
                                    transcript,
                                )?,
                            }
                        }
                        if send_secret {
                            connection_try!(
                                session
                                    .connection_mut()
                                    .send_secret(password.as_str())
                                    .await
                            );
                            ui.apply_action(
                                ShellAction::Notice(Notice::info("password sent")),
                                transcript,
                            )
                            .map_err(boxed_error)?;
                            secret_input = true;
                        }
                    }
                    ShellInput::Line(input_line) => {
                        let submission_context = context.current().clone();
                        probe.begin_submit();
                        let (next_outcome, submitted_line) = handle_submit(
                            ui,
                            context,
                            session,
                            jobs,
                            lifecycle,
                            input_line,
                            &mut outbound,
                            transcript,
                        )?;
                        if history.sync(ui, context.current()) {
                            dirty = true;
                        }
                        let input_submitted = !outbound.inputs.is_empty();
                        ui.finish_submit(input_submitted);
                        pending_submitted_line = Some((submission_context, submitted_line));
                        if let Some(next_outcome) = next_outcome {
                            outcome = next_outcome;
                            running = false;
                        }
                    }
                }

                if history.sync(ui, context.current()) {
                    dirty = true;
                }
                if !running && pending_submitted_line.is_none() {
                    probe.cancel_submit();
                    break;
                }
                let line_count = match flush_outbound(&mut outbound, session).await {
                    Ok(line_count) => line_count,
                    Err(error) => {
                        tracing::warn!(%error, "connection write failed");
                        probe.cancel_submit();
                        if running {
                            outcome = ShellOutcome::ConnectionLost;
                        }
                        break;
                    }
                };
                if secret_input || line_count > 0 {
                    probe.finish_submit(line_count, secret_input);
                } else {
                    probe.cancel_submit();
                }
                if let Some((submission_context, submitted_line)) = pending_submitted_line {
                    history.record(submission_context, submitted_line);
                }
                if !running {
                    break;
                }
            }
            Wake::Input(Some(Err(error))) => return Err(error.into()),
            Wake::Input(None) => running = false,
        }
    }

    Ok(outcome)
}

fn apply_runtime_actions<S: Shell>(
    ui: &mut S,
    context: &mut ContextTracker,
    actions: impl IntoIterator<Item = EngineAction>,
    outbound: &mut Outbound,
    dirty: &mut bool,
    transcript: &mut Transcript,
) -> anyhow::Result<()> {
    for action in actions {
        apply_engine_action(ui, context, action, outbound, transcript)?;
        *dirty = true;
    }
    Ok(())
}

fn apply_package_settings<S: Shell>(
    settings: Vec<PackageSettings>,
    shell_config: &mut ShellConfig,
    ui: &mut S,
    session: &mut SessionLifecycle,
    transcript: &mut Transcript,
) -> anyhow::Result<()> {
    let mut gmcp_changed = false;
    for settings in settings {
        if let Some(modules) = settings.gmcp_modules() {
            session.engine_mut().set_gmcp_baseline(Some(modules));
            gmcp_changed = true;
        }
        settings
            .apply_shell(shell_config)
            .map_err(anyhow::Error::msg)?;
    }
    transcript
        .set_limits(shell_config.transcript_lines)
        .map_err(|error| boxed_error(Box::new(error)))?;
    ui.apply_config(shell_config.clone()).map_err(boxed_error)?;
    if gmcp_changed {
        session.sync_gmcp_modules();
    }
    Ok(())
}

async fn flush_outbound(
    outbound: &mut Outbound,
    session: &mut SessionLifecycle,
) -> io::Result<usize> {
    let line_count = flush_input(outbound, session.connection_mut()).await?;
    session.sync_gmcp_modules();
    flush_gmcp(outbound, session.connection_mut()).await?;
    Ok(line_count)
}

async fn flush_input(
    outbound: &mut Outbound,
    connection: &mut ConnectionSlot,
) -> io::Result<usize> {
    let lines = std::mem::take(&mut outbound.inputs);
    let count = lines.len();
    for mut line in lines {
        let result = connection.send_line(&line).await;
        line.zeroize();
        result?;
    }
    Ok(count)
}

async fn flush_gmcp(outbound: &mut Outbound, connection: &mut ConnectionSlot) -> io::Result<()> {
    for message in std::mem::take(&mut outbound.gmcp) {
        connection.send_gmcp(&message).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use halbarad_engine::TelnetEngine;
    use halbarad_input::{InputLine, InputLineFragment};
    use halbarad_package::SystemGit;
    use halbarad_protocol::TerminalSize;
    use halbarad_script::ScriptedEngine;
    use halbarad_shell::{PromptEchoPolicy, ShellConfig};
    use halbarad_user_state::UserStateService;
    use tokio::sync::Notify;

    use super::*;
    use crate::history::HistoryCoordinator;
    use crate::outcome::ShellOutcome;
    use crate::session::SessionLifecycle;

    struct WaitForPackageShell {
        inputs: VecDeque<String>,
        loaded: Arc<Notify>,
        handled: Arc<Mutex<Vec<String>>>,
        applied: Arc<Mutex<Vec<ShellConfig>>>,
    }

    impl Shell for WaitForPackageShell {
        type InputEvent = String;

        fn open(
            _endpoint: &str,
            _config: ShellConfig,
            _transcript: &mut Transcript,
        ) -> Result<Self, halbarad_shell::ShellError> {
            unreachable!("tests drive event_loop directly")
        }

        fn apply_config(&mut self, config: ShellConfig) -> Result<(), halbarad_shell::ShellError> {
            self.applied.lock().unwrap().push(config);
            Ok(())
        }

        fn reset_session(
            &mut self,
            _endpoint: &str,
            _transcript: &mut Transcript,
        ) -> Result<(), halbarad_shell::ShellError> {
            Ok(())
        }

        fn clear_history(&mut self) {}

        fn restore_history(&mut self, _entries: Vec<String>) {}

        async fn next_input(&mut self) -> Option<io::Result<Self::InputEvent>> {
            if let Some(input) = self.inputs.pop_front() {
                return Some(Ok(input));
            }
            self.loaded.notified().await;
            Some(Ok("/quit".to_owned()))
        }

        fn apply_action(
            &mut self,
            action: ShellAction,
            _transcript: &mut Transcript,
        ) -> Result<(), halbarad_shell::ShellError> {
            if let ShellAction::Notice(notice) = action
                && notice.text.starts_with("Loaded: dev (")
            {
                self.loaded.notify_one();
            }
            Ok(())
        }

        fn render(
            &mut self,
            _transcript: &mut Transcript,
        ) -> Result<(usize, TerminalSize), halbarad_shell::ShellError> {
            Ok((0, TerminalSize { cols: 80, rows: 24 }))
        }

        fn handle_input(
            &mut self,
            event: Self::InputEvent,
            _transcript: &mut Transcript,
        ) -> Result<ShellInput, halbarad_shell::ShellError> {
            self.handled.lock().unwrap().push(event.clone());
            Ok(ShellInput::Line(InputLine {
                raw_input: event.clone(),
                recalled_history: false,
                repeat_count: 1,
                fragments: vec![InputLineFragment {
                    fragment: event,
                    repeat_count: 1,
                }],
            }))
        }

        fn finish(
            &mut self,
            _transcript: &mut Transcript,
        ) -> Result<(), halbarad_shell::ShellError> {
            Ok(())
        }

        fn set_prompt_echo(&mut self, _policy: PromptEchoPolicy) {}

        fn shell_var_names(&self) -> &[String] {
            &[]
        }

        fn set_shell_vars(&mut self, _values: std::collections::BTreeMap<String, String>) -> bool {
            false
        }

        fn tick_busy(&mut self) -> bool {
            false
        }

        fn finish_submit(&mut self, _input_submitted: bool) {}
    }

    #[tokio::test]
    async fn package_completion_wakes_event_loop_and_updates_runtime() {
        let home = tempfile::tempdir().unwrap();
        let package = tempfile::tempdir().unwrap();
        std::fs::write(
            package.path().join("halbarad-package.toml"),
            r#"
                schema = 1
                scripts = ["main.luau"]

                [gmcp]
                modules = ["Core 1", "Room 7"]

                [shell]
                banner = "Package ${endpoint}"
                transcript_lines = 2
            "#,
        )
        .unwrap();
        std::fs::write(package.path().join("main.luau"), "marker = 1").unwrap();
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine
            .open_package_runtime(home.path().to_path_buf(), Arc::new(SystemGit::new()))
            .unwrap();
        let mut session = SessionLifecycle::new(engine, None);
        let service = UserStateService::spawn();
        let mut history = HistoryCoordinator::new(service.handle());
        let mut context = ContextTracker::disconnected();
        let mut actions = Vec::new();
        let mut transcript = Transcript::default();
        let mut shell_config = ShellConfig::default();
        shell_config.banner = "User".to_owned();
        let applied = Arc::new(Mutex::new(Vec::new()));
        let loaded = Arc::new(Notify::new());
        let mut shell = WaitForPackageShell {
            inputs: VecDeque::from([format!(
                "/packages add-local {} as dev",
                package.path().display()
            )]),
            loaded: Arc::clone(&loaded),
            handled: Arc::new(Mutex::new(Vec::new())),
            applied: Arc::clone(&applied),
        };

        let mut jobs = JobSlot::<CommandCompletion>::new();
        let mut lifecycle = LifecycleSlot::new();
        let outcome = tokio::time::timeout(
            Duration::from_secs(1),
            run(
                &mut shell,
                &mut session,
                &mut context,
                &mut history,
                &mut jobs,
                &mut lifecycle,
                &mut actions,
                &mut transcript,
                &mut shell_config,
            ),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(matches!(outcome, ShellOutcome::Quit));
        assert!(session.engine().package_is_loaded("dev"));
        assert_eq!(session.engine().scripts().len(), 1);
        assert_eq!(shell_config.banner, "Package ${endpoint}");
        assert_eq!(transcript.max_lines(), 2);
        assert_eq!(session.engine().gmcp_modules(), ["Core 1", "Room 7"]);
        assert_eq!(
            applied
                .lock()
                .unwrap()
                .last()
                .map(|config| config.banner.as_str()),
            Some("Package ${endpoint}")
        );
        service.shutdown().await;
    }

    #[tokio::test]
    async fn pending_lifecycle_keeps_processing_input_and_exits_on_quit() {
        let engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        let mut session = SessionLifecycle::new(engine, None);
        let service = UserStateService::spawn();
        let mut history = HistoryCoordinator::new(service.handle());
        let mut context = ContextTracker::disconnected();
        let mut actions = Vec::new();
        let mut transcript = Transcript::default();
        let mut shell_config = ShellConfig::default();
        let handled = Arc::new(Mutex::new(Vec::new()));
        let mut shell = WaitForPackageShell {
            inputs: VecDeque::from(["look".to_owned(), "/quit".to_owned()]),
            loaded: Arc::new(Notify::new()),
            handled: Arc::clone(&handled),
            applied: Arc::new(Mutex::new(Vec::new())),
        };
        let mut jobs = JobSlot::<CommandCompletion>::new();
        let mut lifecycle = LifecycleSlot::new();
        lifecycle.start(
            "connecting to example:1",
            std::future::pending::<ShellOutcome>(),
        );

        let outcome = tokio::time::timeout(
            Duration::from_secs(1),
            run(
                &mut shell,
                &mut session,
                &mut context,
                &mut history,
                &mut jobs,
                &mut lifecycle,
                &mut actions,
                &mut transcript,
                &mut shell_config,
            ),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(matches!(outcome, ShellOutcome::Quit));
        assert_eq!(handled.lock().unwrap().as_slice(), ["look", "/quit"]);
        assert!(lifecycle.is_busy());
        service.shutdown().await;
    }

    #[tokio::test]
    async fn completed_lifecycle_returns_to_supervisor() {
        let engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        let mut session = SessionLifecycle::new(engine, None);
        let service = UserStateService::spawn();
        let mut history = HistoryCoordinator::new(service.handle());
        let mut context = ContextTracker::disconnected();
        let mut actions = Vec::new();
        let mut transcript = Transcript::default();
        let mut shell_config = ShellConfig::default();
        let mut shell = WaitForPackageShell {
            inputs: VecDeque::new(),
            loaded: Arc::new(Notify::new()),
            handled: Arc::new(Mutex::new(Vec::new())),
            applied: Arc::new(Mutex::new(Vec::new())),
        };
        let mut jobs = JobSlot::<CommandCompletion>::new();
        let mut lifecycle = LifecycleSlot::new();
        lifecycle.start("disconnecting", async {
            ShellOutcome::DisconnectFinished {
                detail: halbarad_protocol::SessionEndDetail::Disconnect,
                result: Ok(()),
            }
        });

        let outcome = tokio::time::timeout(
            Duration::from_secs(1),
            run(
                &mut shell,
                &mut session,
                &mut context,
                &mut history,
                &mut jobs,
                &mut lifecycle,
                &mut actions,
                &mut transcript,
                &mut shell_config,
            ),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(matches!(
            outcome,
            ShellOutcome::DisconnectFinished {
                detail: halbarad_protocol::SessionEndDetail::Disconnect,
                result: Ok(()),
            }
        ));
        assert!(!lifecycle.is_busy());
        service.shutdown().await;
    }
}
