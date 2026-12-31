use std::io;
use std::path::PathBuf;
use std::sync::Arc;

use halbarad_config::{MudPreset, RuntimeConfig, UserConfig};
use halbarad_engine::{Engine, EngineAction, TelnetEngine};
use halbarad_package::SystemGit;
use halbarad_play_logs::{PlayLogsOptions, PlayLogsService};
use halbarad_protocol::{ProtocolJournal, SessionEndDetail};
use halbarad_script::ScriptedEngine;
use halbarad_shell::{Notice, Shell};
use halbarad_transcript::Transcript;
use halbarad_user_state::{ContextTracker, UserStateOptions, UserStateService};

use super::boxed_error;
use super::commands::CommandCompletion;
use super::connection::{ConnectionSlot, normalize_endpoint};
use super::event_loop;
use super::help;
use super::history::HistoryCoordinator;
use super::job::JobSlot;
use super::lifecycle::LifecycleSlot;
use super::notice::{
    already_connected_notice, apply_notice, fixed_target_notice, no_connect_target_notice,
};
use super::outcome::ShellOutcome;
use super::session::SessionLifecycle;
use super::startup;

/// Connection target resolved from the CLI input or the first `/connect`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StartupTarget {
    Endpoint(String),
    Preset(MudPreset),
}

impl StartupTarget {
    /// Resolve an input as a preset name when configured, otherwise a raw endpoint.
    pub fn resolve(input: String, user_config: &UserConfig) -> Self {
        match user_config.preset(&input) {
            Some(preset) => Self::Preset(preset.clone()),
            None => Self::Endpoint(input),
        }
    }

    fn endpoint(&self) -> &str {
        match self {
            Self::Endpoint(endpoint) => endpoint,
            Self::Preset(preset) => &preset.endpoint,
        }
    }

    fn label(&self) -> &str {
        match self {
            Self::Endpoint(endpoint) => endpoint,
            Self::Preset(preset) => &preset.name,
        }
    }
}

pub struct SupervisorOptions {
    /// Initial connect target retained by the supervisor.
    pub target: Option<StartupTarget>,
    /// App home used for package registry/store storage. `None` disables package storage.
    pub package_home: Option<PathBuf>,
    /// User-state database configuration. `None` starts with persistence unavailable.
    pub user_state: Option<UserStateOptions>,
}

pub struct Supervisor<'a> {
    user_config: &'a UserConfig,
    runtime_config: &'a mut RuntimeConfig,
    target: Option<StartupTarget>,
    session: SessionLifecycle,
    context: ContextTracker,
    pending_notices: Vec<Notice>,
    pending_actions: Vec<EngineAction>,
    transcript: Transcript,
    play_logs: Option<PlayLogsService>,
    user_state: UserStateService,
}

pub struct SupervisorBuilder<'a> {
    user_config: &'a UserConfig,
    runtime_config: &'a mut RuntimeConfig,
    options: SupervisorOptions,
    journal: Option<Arc<dyn ProtocolJournal>>,
    startup_notices: Vec<Notice>,
    play_logs: Option<PlayLogsOptions>,
}

impl<'a> SupervisorBuilder<'a> {
    pub fn with_journal(mut self, journal: Option<Arc<dyn ProtocolJournal>>) -> Self {
        self.journal = journal;
        self
    }

    /// Add notices generated before the shell exists to the startup queue.
    pub fn with_startup_notices(mut self, notices: impl IntoIterator<Item = Notice>) -> Self {
        self.startup_notices.extend(notices);
        self
    }

    /// Configure play logging for this supervisor, or `None` to disable it.
    pub fn with_play_logs(mut self, play_logs: Option<PlayLogsOptions>) -> Self {
        self.play_logs = play_logs;
        self
    }

    pub async fn build(self) -> anyhow::Result<Supervisor<'a>> {
        let Self {
            user_config,
            runtime_config,
            mut options,
            journal,
            startup_notices,
            play_logs,
        } = self;
        let mut engine =
            ScriptedEngine::new(TelnetEngine::new()).map_err(|error| anyhow::anyhow!("{error}"))?;

        let target = options.target.take();
        let (endpoint, startup_packages) = match target.as_ref() {
            Some(StartupTarget::Endpoint(endpoint)) => {
                (Some(normalize_endpoint(endpoint)), Vec::new())
            }
            Some(StartupTarget::Preset(preset)) => (
                Some(normalize_endpoint(&preset.endpoint)),
                preset.packages.clone(),
            ),
            None => (None, Vec::new()),
        };
        let package_error = match options.package_home.take() {
            Some(home) => match engine.open_package_runtime(home, Arc::new(SystemGit::new())) {
                Ok(()) => None,
                Err(error) => Some(format!("packages failed: {error}")),
            },
            None => None,
        };
        let mut pending_actions = startup::load_startup_scripts(&mut engine, &user_config.scripts);
        if package_error.is_none() {
            pending_actions.extend(
                startup::load_startup_packages(&mut engine, &startup_packages, runtime_config)
                    .await,
            );
        }
        let mut pending_notices = startup_notices;
        if let Some(error) = package_error {
            pending_notices.push(Notice::error(error));
        }
        let mut session = SessionLifecycle::new(engine, journal);
        help::apply(runtime_config);
        let (transcript, play_logs) = match play_logs {
            Some(options) => match PlayLogsService::start(options) {
                Ok(service) => {
                    let transcript = Transcript::with_observer(
                        user_config.lines_transcript_memory,
                        service.observer(),
                    )?;
                    (transcript, Some(service))
                }
                Err(error) => {
                    pending_notices.push(Notice::warning(format!("play logs disabled: {error}")));
                    (Transcript::new(user_config.lines_transcript_memory)?, None)
                }
            },
            None => (Transcript::new(user_config.lines_transcript_memory)?, None),
        };
        if let Some(endpoint) = &endpoint {
            match session.connect(endpoint).await {
                Ok(actions) => pending_actions.extend(actions),
                Err(error) => {
                    pending_notices.push(Notice::error(format!("connect failed: {error}")))
                }
            }
        }
        let context = if session.is_connected() {
            ContextTracker::new(session.endpoint())
        } else {
            ContextTracker::disconnected()
        };
        let user_state = UserStateService::spawn(
            options
                .user_state
                .take()
                .unwrap_or_else(UserStateOptions::disabled),
        );

        Ok(Supervisor {
            user_config,
            runtime_config,
            target,
            session,
            context,
            pending_notices,
            pending_actions,
            transcript,
            play_logs,
            user_state,
        })
    }
}

impl<'a> Supervisor<'a> {
    pub fn builder<'b>(
        user_config: &'b UserConfig,
        runtime_config: &'b mut RuntimeConfig,
        options: SupervisorOptions,
    ) -> SupervisorBuilder<'b> {
        SupervisorBuilder {
            user_config,
            runtime_config,
            options,
            journal: None,
            startup_notices: Vec::new(),
            play_logs: None,
        }
    }

    pub async fn run<S: Shell>(mut self) -> anyhow::Result<()> {
        let result = self.run_loop::<S>().await;
        self.transcript.clear_observer();
        if let Some(play_logs) = self.play_logs.take()
            && let Err(error) = play_logs.shutdown()
        {
            tracing::warn!(%error, "play logs shutdown failed");
        }
        self.user_state.shutdown().await;
        result
    }

    fn repoll_shell_vars<S: Shell>(&self, ui: &mut S) {
        let names = ui.shell_var_names();
        if names.is_empty() {
            return;
        }
        let values = self.session.engine().shell_vars(names);
        ui.set_shell_vars(values);
    }

    fn start_connect_transition(&mut self, lifecycle: &mut LifecycleSlot, endpoint: String) {
        match self.session.prepare_connect(&endpoint) {
            Ok(connection) => {
                let label = format!("connecting to {endpoint}");
                lifecycle.start(label, async move {
                    ShellOutcome::ConnectFinished {
                        endpoint,
                        result: connection.await,
                    }
                });
            }
            Err(error) => self
                .pending_notices
                .push(Notice::error(format!("connect failed: {error}"))),
        }
    }

    fn start_disconnect_transition(
        &mut self,
        lifecycle: &mut LifecycleSlot,
        detail: SessionEndDetail,
    ) {
        let closing = self.session.prepare_disconnect(detail);
        lifecycle.start("disconnecting", async move {
            ShellOutcome::DisconnectFinished {
                detail,
                result: closing.await,
            }
        });
    }

    fn apply_connect_finished<S: Shell>(
        &mut self,
        ui: &mut S,
        endpoint: String,
        result: io::Result<ConnectionSlot>,
        history: &mut HistoryCoordinator,
    ) -> anyhow::Result<()> {
        match result {
            Ok(connection) => {
                let actions = self.session.apply_connected(endpoint.clone(), connection);
                self.pending_actions.extend(actions);
                self.context.reset(Some(endpoint.as_str()));
                ui.reset_session(&endpoint, &mut self.transcript)
                    .map_err(boxed_error)?;
                history.sync(ui, self.context.current());
                self.repoll_shell_vars(ui);
            }
            Err(error) => self
                .pending_notices
                .push(Notice::error(format!("connect failed: {error}"))),
        }
        Ok(())
    }

    fn apply_disconnect_finished<S: Shell>(
        &mut self,
        ui: &mut S,
        detail: SessionEndDetail,
        result: io::Result<()>,
        history: &mut HistoryCoordinator,
    ) -> anyhow::Result<()> {
        let outcome = self.session.apply_disconnected(result);
        match (detail, &outcome.close_result) {
            (SessionEndDetail::Disconnect, Err(error)) => self
                .pending_notices
                .push(Notice::error(format!("disconnect failed: {error}"))),
            (SessionEndDetail::Error, Err(error)) => {
                tracing::warn!(
                    %error,
                    "connection close failed after server disconnect"
                );
            }
            _ => {}
        }
        self.pending_actions.extend(outcome.actions);
        self.context.reset(None);
        ui.reset_session(self.session.endpoint(), &mut self.transcript)
            .map_err(boxed_error)?;
        history.sync(ui, self.context.current());
        self.repoll_shell_vars(ui);
        if detail == SessionEndDetail::Error {
            self.pending_notices
                .push(Notice::warning("connection lost"));
        }
        Ok(())
    }

    async fn run_loop<S: Shell>(&mut self) -> anyhow::Result<()> {
        let mut history = HistoryCoordinator::new(self.user_state.handle());
        let mut ui = match S::open(
            self.session.endpoint(),
            self.runtime_config.clone(),
            self.user_config.lines_replay_resize,
            self.user_config.notifications,
            self.user_config.completion,
            &mut self.transcript,
        ) {
            Ok(ui) => ui,
            Err(error) => {
                if let Err(close_error) =
                    self.session.close_transport(SessionEndDetail::Error).await
                {
                    tracing::warn!(
                        error = %close_error,
                        "connection close failed after shell open error"
                    );
                }
                return Err(boxed_error(error));
            }
        };

        let lifecycle_result: anyhow::Result<()> = async {
            history.sync(&mut ui, self.context.current());
            self.repoll_shell_vars(&mut ui);
            let mut jobs = JobSlot::<CommandCompletion>::new();
            let mut lifecycle = LifecycleSlot::new();
            loop {
                let notices = std::mem::take(&mut self.pending_notices);
                for notice in notices {
                    apply_notice(&mut ui, notice, &mut self.transcript)?;
                }
                let outcome = event_loop::run(
                    &mut ui,
                    &mut self.session,
                    &mut self.context,
                    &mut history,
                    &mut jobs,
                    &mut lifecycle,
                    &mut self.pending_actions,
                    &mut self.transcript,
                    self.play_logs.as_ref(),
                    &mut self.runtime_config,
                )
                .await?;
                match outcome {
                    ShellOutcome::Quit => break Ok(()),
                    ShellOutcome::Connect(argument) => {
                        if self.session.is_connected() {
                            self.pending_notices
                                .push(already_connected_notice(self.session.endpoint()));
                            continue;
                        }
                        let endpoint = match argument {
                            Some(argument) => {
                                if let Some(target) = &self.target {
                                    self.pending_notices
                                        .push(fixed_target_notice(target.label()));
                                    continue;
                                }
                                let target = StartupTarget::resolve(argument, self.user_config);
                                if let StartupTarget::Preset(preset) = &target
                                    && !preset.packages.is_empty()
                                {
                                    let actions = startup::load_startup_packages(
                                        self.session.engine_mut(),
                                        &preset.packages,
                                        self.runtime_config,
                                    )
                                    .await;
                                    ui.apply_config(self.runtime_config.clone())
                                        .map_err(boxed_error)?;
                                    self.session.sync_gmcp_modules();
                                    self.pending_actions.extend(actions);
                                }
                                let endpoint = target.endpoint().to_owned();
                                self.target = Some(target);
                                endpoint
                            }
                            None => match &self.target {
                                Some(target) => target.endpoint().to_owned(),
                                None => {
                                    self.pending_notices.push(no_connect_target_notice());
                                    continue;
                                }
                            },
                        };
                        self.start_connect_transition(
                            &mut lifecycle,
                            normalize_endpoint(&endpoint),
                        );
                    }
                    ShellOutcome::Disconnect => {
                        if !self.session.is_connected() {
                            self.pending_notices.push(Notice::info("not connected"));
                        } else {
                            self.start_disconnect_transition(
                                &mut lifecycle,
                                SessionEndDetail::Disconnect,
                            );
                        }
                    }
                    ShellOutcome::ConnectionLost => {
                        self.start_disconnect_transition(&mut lifecycle, SessionEndDetail::Error);
                    }
                    ShellOutcome::ConnectFinished { endpoint, result } => {
                        self.apply_connect_finished(&mut ui, endpoint, result, &mut history)?;
                    }
                    ShellOutcome::DisconnectFinished { detail, result } => {
                        self.apply_disconnect_finished(&mut ui, detail, result, &mut history)?;
                    }
                }
            }
        }
        .await;

        match lifecycle_result {
            Ok(()) => {
                let finish_result = ui.finish(&mut self.transcript).map_err(boxed_error);
                let close_result = self.session.close_transport(SessionEndDetail::Quit).await;
                match (finish_result, close_result) {
                    (Err(error), Err(close_error)) => {
                        tracing::warn!(
                            error = %close_error,
                            "connection close failed after shell finish error"
                        );
                        Err(error)
                    }
                    (Err(error), Ok(())) => Err(error),
                    (Ok(()), Err(error)) => Err(error.into()),
                    (Ok(()), Ok(())) => Ok(()),
                }
            }
            Err(error) => {
                if let Err(finish_error) = ui.finish(&mut self.transcript) {
                    tracing::warn!(
                        error = %finish_error,
                        "shell finish failed after lifecycle error"
                    );
                }
                if let Err(close_error) =
                    self.session.close_transport(SessionEndDetail::Error).await
                {
                    tracing::warn!(
                        error = %close_error,
                        "connection close failed after lifecycle error"
                    );
                }
                Err(error)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::io;
    use std::sync::{Arc, Mutex};
    use std::time::Instant;

    use halbarad_engine::Engine;
    use halbarad_input::{InputLine, InputLineFragment, InputSyntax};
    use halbarad_package::{PackageManager, SystemGit};
    use halbarad_protocol::TerminalSize;
    use halbarad_script::PackageOperation;
    use halbarad_shell::{PromptEchoPolicy, ShellAction, ShellInput};

    use super::*;

    async fn execute_package_operation(
        engine: &mut halbarad_script::ScriptedEngine<halbarad_engine::TelnetEngine>,
        runtime_config: &mut RuntimeConfig,
        operation: PackageOperation,
    ) -> Vec<EngineAction> {
        let prepared = engine.package_preparation_input(operation).prepare().await;
        engine.apply_package_preparation(prepared, runtime_config)
    }

    fn write_package(dir: &tempfile::TempDir, manifest: &str) {
        std::fs::write(dir.path().join("halbarad-package.toml"), manifest).unwrap();
        std::fs::write(dir.path().join("main.luau"), "marker = true").unwrap();
    }

    #[tokio::test]
    async fn package_settings_apply_in_load_order_and_reload_wins() {
        let home = tempfile::tempdir().unwrap();
        let package_a = tempfile::tempdir().unwrap();
        let package_b = tempfile::tempdir().unwrap();
        write_package(
            &package_a,
            r#"
                schema = 1
                scripts = ["main.luau"]

                banner = "A"

                [dock.content3]
                left = "A-left"
            "#,
        );
        write_package(
            &package_b,
            r#"
                schema = 1
                scripts = ["main.luau"]

                banner = "B"
            "#,
        );
        let mut manager = PackageManager::open(home.path(), Arc::new(SystemGit::new())).unwrap();
        manager.add_local(package_a.path(), Some("a")).unwrap();
        manager.add_local(package_b.path(), Some("b")).unwrap();
        drop(manager);

        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine
            .open_package_runtime(home.path().to_path_buf(), Arc::new(SystemGit::new()))
            .unwrap();
        let mut runtime_config = RuntimeConfig::default();
        runtime_config.banner = "User".to_owned();
        runtime_config.dock.layout.rows[2].left = "User-left".to_owned();

        execute_package_operation(
            &mut engine,
            &mut runtime_config,
            PackageOperation::Load("a".to_owned()),
        )
        .await;
        assert_eq!(runtime_config.banner, "A");
        assert_eq!(runtime_config.dock.layout.rows[2].left, "A-left");

        execute_package_operation(
            &mut engine,
            &mut runtime_config,
            PackageOperation::Load("b".to_owned()),
        )
        .await;
        assert_eq!(runtime_config.banner, "B");
        assert_eq!(runtime_config.dock.layout.rows[2].left, "A-left");

        write_package(
            &package_a,
            r#"
                schema = 1
                scripts = ["main.luau"]

                banner = "A2"
            "#,
        );
        execute_package_operation(
            &mut engine,
            &mut runtime_config,
            PackageOperation::Reload("a".to_owned()),
        )
        .await;
        assert_eq!(runtime_config.banner, "A2");
        assert_eq!(runtime_config.dock.layout.rows[2].left, "A-left");
    }

    fn local_package(script: &str) -> tempfile::TempDir {
        let package = tempfile::tempdir().unwrap();
        std::fs::write(
            package.path().join("halbarad-package.toml"),
            "schema = 1\nscripts = [\"main.luau\"]\n",
        )
        .unwrap();
        std::fs::write(package.path().join("main.luau"), script).unwrap();
        package
    }

    #[derive(Default)]
    struct Recorder {
        events: Mutex<Vec<String>>,
        inputs: Mutex<VecDeque<String>>,
        finish_submits: Mutex<Vec<bool>>,
        connection_finished: tokio::sync::Notify,
    }

    impl Recorder {
        fn push(&self, event: impl Into<String>) {
            self.events.lock().unwrap().push(event.into());
        }

        fn events(&self) -> Vec<String> {
            self.events.lock().unwrap().clone()
        }

        fn finish_submits(&self) -> Vec<bool> {
            self.finish_submits.lock().unwrap().clone()
        }
    }

    thread_local! {
        static TEST_RECORDER: RefCell<Option<Arc<Recorder>>> = const { RefCell::new(None) };
    }

    fn install_recorder(inputs: impl IntoIterator<Item = String>) -> Arc<Recorder> {
        let recorder = Arc::new(Recorder::default());
        recorder.inputs.lock().unwrap().extend(inputs);
        TEST_RECORDER.with(|cell| *cell.borrow_mut() = Some(Arc::clone(&recorder)));
        recorder
    }

    struct RecordingShell {
        recorder: Arc<Recorder>,
        wait_for_connection: bool,
        connected: bool,
    }

    impl Shell for RecordingShell {
        type InputEvent = String;

        fn open(
            endpoint: &str,
            _config: RuntimeConfig,
            _resize_replay_lines: usize,
            _notifications: halbarad_config::NotificationWhen,
            _completion: halbarad_input::CompletionConfig,
            _transcript: &mut halbarad_transcript::Transcript,
        ) -> Result<Self, halbarad_shell::ShellError> {
            let recorder = TEST_RECORDER
                .with(|cell| cell.borrow_mut().take())
                .expect("recorder installed before run");
            recorder.push(format!("open:{endpoint}"));
            Ok(Self {
                recorder,
                wait_for_connection: false,
                connected: endpoint != "disconnected",
            })
        }

        fn apply_config(
            &mut self,
            config: RuntimeConfig,
        ) -> Result<(), halbarad_shell::ShellError> {
            self.recorder
                .push(format!("apply_config:{}", config.banner));
            Ok(())
        }

        fn reset_session(
            &mut self,
            endpoint: &str,
            _transcript: &mut halbarad_transcript::Transcript,
        ) -> Result<(), halbarad_shell::ShellError> {
            self.recorder.push(format!("reset_session:{endpoint}"));
            self.connected = endpoint != "disconnected";
            self.recorder.connection_finished.notify_one();
            Ok(())
        }

        fn clear_history(&mut self) {
            self.recorder.push("clear_history");
        }

        fn restore_history(&mut self, _entries: Vec<String>) {}

        async fn next_input(&mut self) -> Option<io::Result<Self::InputEvent>> {
            if self.wait_for_connection {
                self.recorder.connection_finished.notified().await;
                self.wait_for_connection = false;
            }
            let input = self.recorder.inputs.lock().unwrap().pop_front()?;
            let is_connect = input == "/connect"
                || input
                    .strip_prefix("/connect ")
                    .is_some_and(|target| !target.trim().is_empty());
            self.wait_for_connection = is_connect || (input == "/disconnect" && self.connected);
            Some(Ok(input))
        }

        fn apply_action(
            &mut self,
            action: ShellAction,
            _transcript: &mut halbarad_transcript::Transcript,
        ) -> Result<(), halbarad_shell::ShellError> {
            match action {
                ShellAction::Notice(notice) => {
                    let text = format!("notice:{}", notice.text);
                    if notice.text.starts_with("connect failed: ")
                        || notice.text.starts_with("target fixed to ")
                        || notice.text.starts_with("no connect target")
                    {
                        self.recorder.connection_finished.notify_one();
                    }
                    self.recorder.push(text)
                }
                ShellAction::ScriptOutput(chunk) => self
                    .recorder
                    .push(format!("script:{}", chunk.trim_end_matches('\n'))),
                ShellAction::EngineOutput(text) => self
                    .recorder
                    .push(format!("engine:{}", text.trim_end_matches('\n'))),
                _ => {}
            }
            Ok(())
        }

        fn render(
            &mut self,
            _transcript: &mut halbarad_transcript::Transcript,
        ) -> Result<(usize, TerminalSize, halbarad_shell::FrameTimings), halbarad_shell::ShellError>
        {
            Ok((
                0,
                TerminalSize { cols: 80, rows: 24 },
                halbarad_shell::FrameTimings::default(),
            ))
        }

        fn handle_input(
            &mut self,
            event: Self::InputEvent,
            _transcript: &mut halbarad_transcript::Transcript,
        ) -> Result<ShellInput, halbarad_shell::ShellError> {
            let fragments = InputSyntax::new(';')
                .split_commands(&event)
                .into_iter()
                .map(|fragment| InputLineFragment {
                    fragment,
                    repeat_count: 1,
                })
                .collect();
            Ok(ShellInput::Line(InputLine {
                raw_input: event,
                recalled_history: false,
                repeat_count: 1,
                fragments,
            }))
        }

        fn finish(
            &mut self,
            _transcript: &mut halbarad_transcript::Transcript,
        ) -> Result<(), halbarad_shell::ShellError> {
            self.recorder.push("finish");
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

        fn finish_submit(&mut self, input_submitted: bool) {
            self.recorder
                .finish_submits
                .lock()
                .unwrap()
                .push(input_submitted);
        }
    }

    #[tokio::test]
    async fn startup_opens_package_runtime_without_auto_loading() {
        let home = tempfile::tempdir().unwrap();
        let package = tempfile::tempdir().unwrap();
        std::fs::write(
            package.path().join("halbarad-package.toml"),
            "schema = 1\nscripts = [\"main.luau\"]\n",
        )
        .unwrap();
        std::fs::write(package.path().join("main.luau"), r#"pkg_marker = "loaded""#).unwrap();
        let mut manager = PackageManager::open(home.path(), Arc::new(SystemGit::new())).unwrap();
        manager
            .add_local(package.path(), Some("dev-tools"))
            .unwrap();
        drop(manager);

        let user_config = UserConfig::default();
        let mut runtime_config = RuntimeConfig::default();
        let options = SupervisorOptions {
            target: None,
            package_home: Some(home.path().to_path_buf()),
            user_state: Some(UserStateOptions::in_memory()),
        };
        let supervisor = Supervisor::builder(&user_config, &mut runtime_config, options)
            .build()
            .await
            .unwrap();
        assert!(supervisor.session.engine().package_is_configured());
        assert!(!supervisor.session.engine().package_is_loaded("dev-tools"));
        assert!(supervisor.session.engine().scripts().is_empty());
    }

    #[tokio::test]
    async fn startup_auto_loads_preset_packages_before_connect_hooks() {
        let home = tempfile::tempdir().unwrap();
        let package = tempfile::tempdir().unwrap();
        std::fs::write(
            package.path().join("halbarad-package.toml"),
            "schema = 1\nscripts = [\"main.luau\"]\n",
        )
        .unwrap();
        std::fs::write(
            package.path().join("main.luau"),
            r#"connection.on_connect(function() print("pkg hook") end); pkg_marker = "loaded""#,
        )
        .unwrap();
        let mut manager = PackageManager::open(home.path(), Arc::new(SystemGit::new())).unwrap();
        manager
            .add_local(package.path(), Some("dev-tools"))
            .unwrap();
        drop(manager);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = listener.local_addr().unwrap().to_string();
        let accept = tokio::spawn(async move {
            let _ = listener.accept().await;
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        });
        let user_config = UserConfig::default();
        let mut runtime_config = RuntimeConfig::default();
        let options = SupervisorOptions {
            target: Some(StartupTarget::Preset(MudPreset {
                name: "mume".to_owned(),
                endpoint,
                packages: vec!["missing".to_owned(), "dev-tools".to_owned()],
            })),
            package_home: Some(home.path().to_path_buf()),
            user_state: Some(UserStateOptions::in_memory()),
        };

        let mut supervisor = Supervisor::builder(&user_config, &mut runtime_config, options)
            .build()
            .await
            .unwrap();

        assert!(supervisor.session.is_connected());
        assert!(supervisor.session.engine().package_is_loaded("dev-tools"));
        assert!(supervisor.pending_actions.iter().any(|action| matches!(
            action,
            EngineAction::Error(text) if text.starts_with("load failed: package not found: missing")
        )));
        let loaded = supervisor
            .pending_actions
            .iter()
            .position(|action| {
                matches!(
                    action,
                    EngineAction::Notice(text) if text.starts_with("Loaded: dev-tools (")
                )
            })
            .expect("package load notice");
        let hook = supervisor
            .pending_actions
            .iter()
            .position(|action| action == &EngineAction::ScriptOutput("pkg hook".to_owned()))
            .expect("connect hook output");
        assert!(
            loaded < hook,
            "package hook ran during connect: {:?}",
            supervisor.pending_actions
        );

        supervisor
            .session
            .close_transport(SessionEndDetail::Closed)
            .await
            .unwrap();
        accept.abort();
        supervisor.user_state.shutdown().await;
    }

    #[tokio::test]
    async fn startup_scripts_load_before_connect_hooks() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("connect.luau");
        std::fs::write(
            &script,
            r#"connection.on_connect(function() print("hook") end)"#,
        )
        .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = listener.local_addr().unwrap().to_string();
        let accept = tokio::spawn(async move {
            let _ = listener.accept().await;
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        });
        let script_notice = format!("Loaded: {}", script.display());
        let user_config = UserConfig {
            scripts: vec![script],
            ..UserConfig::default()
        };
        let mut runtime_config = RuntimeConfig::default();
        let options = SupervisorOptions {
            target: Some(StartupTarget::Endpoint(endpoint)),
            package_home: None,
            user_state: Some(UserStateOptions::in_memory()),
        };

        let mut supervisor = Supervisor::builder(&user_config, &mut runtime_config, options)
            .build()
            .await
            .unwrap();

        assert!(supervisor.session.is_connected());
        assert_eq!(supervisor.session.engine().scripts().len(), 1);
        assert!(
            supervisor
                .pending_actions
                .contains(&EngineAction::Notice(script_notice))
        );
        assert!(
            supervisor
                .pending_actions
                .contains(&EngineAction::ScriptOutput("hook".to_owned()))
        );

        supervisor
            .session
            .close_transport(SessionEndDetail::Closed)
            .await
            .unwrap();
        accept.abort();
        supervisor.user_state.shutdown().await;
    }

    #[tokio::test]
    async fn malformed_package_registry_is_reported_without_blocking_startup() {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(home.path().join("packages.toml"), "git = 1\n").unwrap();
        let user_config = UserConfig::default();
        let mut runtime_config = RuntimeConfig::default();
        let options = SupervisorOptions {
            target: None,
            package_home: Some(home.path().to_path_buf()),
            user_state: Some(UserStateOptions::in_memory()),
        };
        let supervisor = Supervisor::builder(&user_config, &mut runtime_config, options)
            .build()
            .await
            .unwrap();
        assert!(!supervisor.session.engine().package_is_configured());
        assert!(!supervisor.pending_notices.is_empty());
        assert!(supervisor.session.engine().scripts().is_empty());
    }

    #[tokio::test]
    async fn reset_clears_package_ownership_and_load_restores_it() {
        let home = tempfile::tempdir().unwrap();
        let package = local_package("pkg_marker = 1");
        let mut manager = PackageManager::open(home.path(), Arc::new(SystemGit::new())).unwrap();
        manager.add_local(package.path(), Some("dev")).unwrap();
        drop(manager);

        let user_config = UserConfig::default();
        let mut runtime_config = RuntimeConfig::default();
        let options = SupervisorOptions {
            target: None,
            package_home: Some(home.path().to_path_buf()),
            user_state: Some(UserStateOptions::in_memory()),
        };
        let mut supervisor = Supervisor::builder(&user_config, &mut runtime_config, options)
            .build()
            .await
            .unwrap();
        assert!(!supervisor.session.engine().package_is_loaded("dev"));
        assert!(supervisor.session.engine().scripts().is_empty());

        let actions = execute_package_operation(
            supervisor.session.engine_mut(),
            supervisor.runtime_config,
            PackageOperation::Load("dev".to_owned()),
        )
        .await;
        assert!(actions.iter().any(|action| matches!(
            action,
            EngineAction::Notice(text) if text.starts_with("Loaded: dev (")
        )));
        assert!(supervisor.session.engine().package_is_loaded("dev"));
        assert_eq!(supervisor.session.engine().scripts().len(), 1);

        supervisor.session.reset_script_vm().unwrap();
        assert!(!supervisor.session.engine().package_is_loaded("dev"));
        assert!(supervisor.session.engine().scripts().is_empty());
        assert!(supervisor.session.engine().package_is_configured());

        let actions = execute_package_operation(
            supervisor.session.engine_mut(),
            supervisor.runtime_config,
            PackageOperation::Load("dev".to_owned()),
        )
        .await;
        assert!(actions.iter().any(|action| matches!(
            action,
            EngineAction::Notice(text) if text.starts_with("Loaded: dev (")
        )));
        assert!(supervisor.session.engine().package_is_loaded("dev"));
        assert_eq!(supervisor.session.engine().scripts().len(), 1);
        supervisor.user_state.shutdown().await;
    }

    #[tokio::test]
    async fn package_load_conflict_names_existing_package_identity() {
        let home = tempfile::tempdir().unwrap();
        let package = tempfile::tempdir().unwrap();
        std::fs::write(
            package.path().join("halbarad-package.toml"),
            "schema = 1\nscripts = [\"main.luau\"]\n",
        )
        .unwrap();
        let main = package.path().canonicalize().unwrap().join("main.luau");
        std::fs::write(&main, "loaded = true").unwrap();
        let mut manager = PackageManager::open(home.path(), Arc::new(SystemGit::new())).unwrap();
        manager.add_local(package.path(), Some("alpha")).unwrap();
        manager.add_local(package.path(), Some("beta")).unwrap();
        drop(manager);

        let user_config = UserConfig::default();
        let mut runtime_config = RuntimeConfig::default();
        let options = SupervisorOptions {
            target: None,
            package_home: Some(home.path().to_path_buf()),
            user_state: Some(UserStateOptions::in_memory()),
        };
        let mut supervisor = Supervisor::builder(&user_config, &mut runtime_config, options)
            .build()
            .await
            .unwrap();
        let actions = execute_package_operation(
            supervisor.session.engine_mut(),
            supervisor.runtime_config,
            PackageOperation::Load("alpha".to_owned()),
        )
        .await;
        assert!(actions.iter().any(|action| matches!(
            action,
            EngineAction::Notice(text) if text.starts_with("Loaded: alpha (")
        )));
        assert!(supervisor.session.engine().package_is_loaded("alpha"));
        let expected = format!("alpha ({})", main.display());
        let actions = execute_package_operation(
            supervisor.session.engine_mut(),
            supervisor.runtime_config,
            PackageOperation::Load("beta".to_owned()),
        )
        .await;
        assert!(actions.iter().any(|action| {
            matches!(
                action,
                EngineAction::Error(text)
                    if text.contains("cannot load package beta: script already loaded:")
                        && text.contains(&expected)
            )
        }));
        assert!(!supervisor.session.engine().package_is_loaded("beta"));
        supervisor.user_state.shutdown().await;
    }

    fn test_runtime(banner: &str) -> RuntimeConfig {
        RuntimeConfig {
            banner: banner.to_owned(),
            ..RuntimeConfig::default()
        }
    }

    fn run_with_inputs_and_recorder<S: Shell>(
        inputs: impl IntoIterator<Item = String>,
        options: SupervisorOptions,
        mut runtime_config: RuntimeConfig,
    ) -> (Vec<String>, Arc<Recorder>) {
        let user_config = UserConfig::default();
        let recorder = install_recorder(inputs);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            Supervisor::builder(&user_config, &mut runtime_config, options)
                .build()
                .await
                .unwrap()
                .run::<S>()
                .await
                .unwrap();
        });
        TEST_RECORDER.with(|cell| *cell.borrow_mut() = None);
        (recorder.events(), recorder)
    }

    fn run_with_inputs<S: Shell>(
        inputs: impl IntoIterator<Item = String>,
        options: SupervisorOptions,
        runtime_config: RuntimeConfig,
    ) -> Vec<String> {
        run_with_inputs_and_recorder::<S>(inputs, options, runtime_config).0
    }

    #[test]
    fn supervisor_drives_one_recording_shell_through_disconnect_and_quit() {
        let events = run_with_inputs::<RecordingShell>(
            ["/disconnect".to_owned(), "/quit".to_owned()],
            SupervisorOptions {
                target: None,
                package_home: None,
                user_state: Some(UserStateOptions::in_memory()),
            },
            test_runtime("B ${endpoint}"),
        );

        assert_eq!(
            events,
            [
                "open:disconnected".to_owned(),
                "clear_history".to_owned(),
                "notice:not connected".to_owned(),
                "finish".to_owned(),
            ]
        );
    }

    #[tokio::test]
    async fn supervisor_connects_and_disconnects_through_lifecycle_transitions() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = listener.local_addr().unwrap().to_string();
        let server = tokio::spawn(async move {
            use tokio::io::AsyncReadExt;
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buffer = [0u8; 64];
            while stream.read(&mut buffer).await.is_ok_and(|read| read > 0) {}
        });
        let recorder = install_recorder([
            format!("/connect {endpoint}"),
            "/disconnect".to_owned(),
            "/quit".to_owned(),
        ]);
        let user_config = UserConfig::default();
        let mut runtime_config = RuntimeConfig::default();
        Supervisor::builder(
            &user_config,
            &mut runtime_config,
            SupervisorOptions {
                target: None,
                package_home: None,
                user_state: Some(UserStateOptions::in_memory()),
            },
        )
        .build()
        .await
        .unwrap()
        .run::<RecordingShell>()
        .await
        .unwrap();
        TEST_RECORDER.with(|cell| *cell.borrow_mut() = None);
        let events = recorder.events();
        assert_eq!(
            events,
            [
                "open:disconnected".to_owned(),
                "clear_history".to_owned(),
                format!("reset_session:{endpoint}"),
                "clear_history".to_owned(),
                "reset_session:disconnected".to_owned(),
                "clear_history".to_owned(),
                "finish".to_owned(),
            ]
        );
        tokio::time::timeout(std::time::Duration::from_secs(5), server)
            .await
            .unwrap()
            .unwrap();
    }

    #[test]
    fn failed_connect_reports_notice_through_lifecycle_transition() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = listener.local_addr().unwrap().to_string();
        drop(listener);
        let events = run_with_inputs::<RecordingShell>(
            [format!("/connect {endpoint}"), "/quit".to_owned()],
            SupervisorOptions {
                target: None,
                package_home: None,
                user_state: Some(UserStateOptions::in_memory()),
            },
            RuntimeConfig::default(),
        );
        assert_eq!(&events[..2], ["open:disconnected", "clear_history"]);
        assert!(
            events
                .iter()
                .any(|event| event.starts_with("notice:connect failed: ")),
            "{events:?}"
        );
        assert!(
            !events
                .iter()
                .any(|event| event.starts_with("reset_session:"))
        );
        assert_eq!(events.last().map(String::as_str), Some("finish"));
    }

    #[tokio::test]
    async fn connect_preset_loads_packages_then_fixes_target_and_bare_connect_reconnects() {
        let home = tempfile::tempdir().unwrap();
        let package = local_package(
            r#"connection.on_connect(function() print("pkg hook") end); pkg_marker = "loaded""#,
        );
        std::fs::write(
            package.path().join("halbarad-package.toml"),
            "schema = 1\nscripts = [\"main.luau\"]\nbanner = \"preset-pkg\"\n",
        )
        .unwrap();
        let mut manager = PackageManager::open(home.path(), Arc::new(SystemGit::new())).unwrap();
        manager
            .add_local(package.path(), Some("dev-tools"))
            .unwrap();
        drop(manager);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = listener.local_addr().unwrap().to_string();
        let server = tokio::spawn(async move {
            use tokio::io::AsyncReadExt;
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().await.unwrap();
                tokio::spawn(async move {
                    let mut buffer = [0u8; 64];
                    while stream.read(&mut buffer).await.is_ok_and(|read| read > 0) {}
                });
            }
        });
        let user_config = UserConfig {
            presets: vec![MudPreset {
                name: "mume".to_owned(),
                endpoint: endpoint.clone(),
                packages: vec!["dev-tools".to_owned()],
            }],
            ..UserConfig::default()
        };
        let recorder = install_recorder([
            "/connect mume".to_owned(),
            "/disconnect".to_owned(),
            "/connect other:1".to_owned(),
            "/connect".to_owned(),
            "/quit".to_owned(),
        ]);
        let mut runtime_config = RuntimeConfig::default();
        Supervisor::builder(
            &user_config,
            &mut runtime_config,
            SupervisorOptions {
                target: None,
                package_home: Some(home.path().to_path_buf()),
                user_state: Some(UserStateOptions::in_memory()),
            },
        )
        .build()
        .await
        .unwrap()
        .run::<RecordingShell>()
        .await
        .unwrap();
        TEST_RECORDER.with(|cell| *cell.borrow_mut() = None);
        tokio::time::timeout(std::time::Duration::from_secs(5), server)
            .await
            .unwrap()
            .unwrap();

        let events = recorder.events();
        let connected_event = format!("reset_session:{endpoint}");
        assert_eq!(
            events
                .iter()
                .filter(|event| *event == &connected_event)
                .count(),
            2,
            "{events:?}"
        );
        assert!(
            events.iter().any(|event| {
                event
                    == "notice:target fixed to mume, use /connect to reconnect; restart to specify a new target"
            }),
            "{events:?}"
        );
        assert_eq!(
            events
                .iter()
                .filter(|event| event.starts_with("notice:Loaded: dev-tools ("))
                .count(),
            1,
            "{events:?}"
        );
        assert_eq!(
            events
                .iter()
                .filter(|event| *event == "apply_config:preset-pkg")
                .count(),
            1,
            "{events:?}"
        );
        assert_eq!(
            events
                .iter()
                .filter(|event| *event == "script:pkg hook")
                .count(),
            2,
            "{events:?}"
        );
        assert!(
            events
                .iter()
                .any(|event| *event == "reset_session:disconnected"),
            "{events:?}"
        );
    }

    #[tokio::test]
    async fn startup_target_refuses_other_connect_and_bare_connect_reconnects() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = listener.local_addr().unwrap().to_string();
        let server = tokio::spawn(async move {
            use tokio::io::AsyncReadExt;
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().await.unwrap();
                tokio::spawn(async move {
                    let mut buffer = [0u8; 64];
                    while stream.read(&mut buffer).await.is_ok_and(|read| read > 0) {}
                });
            }
        });
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let other_endpoint = closed.local_addr().unwrap().to_string();
        drop(closed);
        let recorder = install_recorder([
            "/disconnect".to_owned(),
            format!("/connect {other_endpoint}"),
            "/connect".to_owned(),
            "/quit".to_owned(),
        ]);
        let user_config = UserConfig::default();
        let mut runtime_config = RuntimeConfig::default();
        Supervisor::builder(
            &user_config,
            &mut runtime_config,
            SupervisorOptions {
                target: Some(StartupTarget::Endpoint(endpoint.clone())),
                package_home: None,
                user_state: Some(UserStateOptions::in_memory()),
            },
        )
        .build()
        .await
        .unwrap()
        .run::<RecordingShell>()
        .await
        .unwrap();
        TEST_RECORDER.with(|cell| *cell.borrow_mut() = None);
        tokio::time::timeout(std::time::Duration::from_secs(5), server)
            .await
            .unwrap()
            .unwrap();

        let events = recorder.events();
        assert!(
            events.iter().any(|event| {
                event
                    == &format!(
                        "notice:target fixed to {endpoint}, use /connect to reconnect; restart to specify a new target"
                    )
            }),
            "{events:?}"
        );
        assert!(
            !events
                .iter()
                .any(|event| *event == format!("reset_session:{other_endpoint}")),
            "{events:?}"
        );
        assert_eq!(
            events
                .iter()
                .filter(|event| *event == &format!("reset_session:{endpoint}"))
                .count(),
            1,
            "{events:?}"
        );
        assert_eq!(
            events
                .iter()
                .filter(|event| *event == "reset_session:disconnected")
                .count(),
            1,
            "{events:?}"
        );
    }

    #[test]
    fn failed_first_connect_still_fixes_target() {
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = closed.local_addr().unwrap().to_string();
        drop(closed);
        let other_closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let other_endpoint = other_closed.local_addr().unwrap().to_string();
        drop(other_closed);
        let events = run_with_inputs::<RecordingShell>(
            [
                format!("/connect {endpoint}"),
                format!("/connect {other_endpoint}"),
                "/connect".to_owned(),
                "/quit".to_owned(),
            ],
            SupervisorOptions {
                target: None,
                package_home: None,
                user_state: Some(UserStateOptions::in_memory()),
            },
            RuntimeConfig::default(),
        );
        assert_eq!(
            events
                .iter()
                .filter(|event| event.starts_with("notice:connect failed: "))
                .count(),
            2,
            "{events:?}"
        );
        assert!(
            events.iter().any(|event| {
                event
                    == &format!(
                        "notice:target fixed to {endpoint}, use /connect to reconnect; restart to specify a new target"
                    )
            }),
            "{events:?}"
        );
        assert!(
            !events
                .iter()
                .any(|event| event.starts_with("reset_session:")),
            "{events:?}"
        );
    }

    #[test]
    fn bare_connect_without_target_reports_error() {
        let events = run_with_inputs::<RecordingShell>(
            ["/connect".to_owned(), "/quit".to_owned()],
            SupervisorOptions {
                target: None,
                package_home: None,
                user_state: Some(UserStateOptions::in_memory()),
            },
            RuntimeConfig::default(),
        );
        assert_eq!(
            events,
            [
                "open:disconnected".to_owned(),
                "clear_history".to_owned(),
                "notice:no connect target; use /connect <endpoint|preset>".to_owned(),
                "finish".to_owned(),
            ]
        );
    }

    #[test]
    fn reset_runs_inline_and_finalizes_local_submission() {
        let (events, recorder) = run_with_inputs_and_recorder::<RecordingShell>(
            ["/reset".to_owned(), "/quit".to_owned()],
            SupervisorOptions {
                target: None,
                package_home: None,
                user_state: Some(UserStateOptions::in_memory()),
            },
            RuntimeConfig::default(),
        );
        assert!(
            events
                .iter()
                .any(|event| event == "notice:Reset: script VM cleared"),
            "{events:?}"
        );
        assert_eq!(recorder.finish_submits(), [false, false]);
    }

    #[tokio::test]
    async fn lifecycle_outcome_flushes_prior_fragments_and_finalizes_submit() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = listener.local_addr().unwrap().to_string();
        let server = tokio::spawn(async move {
            use tokio::io::AsyncReadExt;
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut bytes = Vec::new();
            let mut buffer = [0u8; 256];
            let deadline = tokio::time::Instant::now() + tokio::time::Duration::from_secs(5);
            while tokio::time::Instant::now() < deadline {
                match tokio::time::timeout(
                    tokio::time::Duration::from_millis(100),
                    stream.read(&mut buffer),
                )
                .await
                {
                    Ok(Ok(0)) => break,
                    Ok(Ok(read)) => {
                        bytes.extend_from_slice(&buffer[..read]);
                        if bytes
                            .windows(b"look\r\n".len())
                            .any(|window| window == b"look\r\n")
                        {
                            break;
                        }
                    }
                    Ok(Err(_)) => break,
                    Err(_) => {}
                }
            }
            bytes
        });
        let recorder = install_recorder(["look;/quit".to_owned()]);
        let user_config = UserConfig::default();
        let mut runtime_config = RuntimeConfig::default();
        Supervisor::builder(
            &user_config,
            &mut runtime_config,
            SupervisorOptions {
                target: Some(StartupTarget::Endpoint(endpoint)),
                package_home: None,
                user_state: Some(UserStateOptions::in_memory()),
            },
        )
        .build()
        .await
        .unwrap()
        .run::<RecordingShell>()
        .await
        .unwrap();
        TEST_RECORDER.with(|cell| *cell.borrow_mut() = None);
        let bytes = server.await.unwrap();
        let received = String::from_utf8_lossy(&bytes);
        assert!(
            received.contains("look\r\n"),
            "prior fragment was not flushed: {received:?}"
        );
        assert_eq!(recorder.finish_submits(), [true]);
    }

    #[tokio::test]
    async fn connect_reuses_engine_and_preserves_epoch_across_endpoints() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("marker.luau");
        std::fs::write(&script, "marker = \"kept\"").unwrap();
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine.load_script(&script).unwrap();

        let closed = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let unreachable = closed.local_addr().unwrap().to_string();
        drop(closed);

        let first_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let first_endpoint = first_listener.local_addr().unwrap().to_string();
        let first_accept = tokio::spawn(async move {
            let _ = first_listener.accept().await;
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        });
        let second_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let second_endpoint = second_listener.local_addr().unwrap().to_string();
        let second_accept = tokio::spawn(async move {
            let _ = second_listener.accept().await;
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        });

        let old_epoch = Instant::now() - std::time::Duration::from_secs(5);
        let user_config = UserConfig::default();
        let mut runtime_config = RuntimeConfig::default();
        let mut supervisor = Supervisor {
            user_config: &user_config,
            runtime_config: &mut runtime_config,
            target: None,
            session: SessionLifecycle::with_started(engine, None, old_epoch),
            context: ContextTracker::disconnected(),
            pending_notices: Vec::new(),
            pending_actions: Vec::new(),
            transcript: Transcript::default(),
            play_logs: None,
            user_state: UserStateService::spawn(UserStateOptions::in_memory()),
        };

        assert!(supervisor.session.connect(&unreachable).await.is_err());
        assert_eq!(supervisor.session.started_at(), old_epoch);
        assert!(!supervisor.session.is_connected());
        assert_eq!(supervisor.session.endpoint(), "disconnected");
        assert_eq!(
            supervisor
                .session
                .engine()
                .shell_vars(&["marker".to_owned()])
                .get("marker")
                .map(String::as_str),
            Some("kept")
        );

        let actions = supervisor.session.connect(&first_endpoint).await.unwrap();
        supervisor.pending_actions.extend(actions);
        supervisor.context.reset(Some(&first_endpoint));
        assert!(supervisor.session.is_connected());
        assert_eq!(supervisor.session.started_at(), old_epoch);
        assert_eq!(supervisor.session.endpoint(), first_endpoint);
        assert_eq!(
            supervisor
                .session
                .engine()
                .shell_vars(&["marker".to_owned()])
                .get("marker")
                .map(String::as_str),
            Some("kept")
        );

        assert!(matches!(
            supervisor.session.prepare_connect(&second_endpoint),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists
        ));

        let close_result = supervisor
            .session
            .prepare_disconnect(SessionEndDetail::Closed)
            .await;
        supervisor.session.apply_disconnected(close_result);
        supervisor.context.reset(None);

        let actions = supervisor.session.connect(&second_endpoint).await.unwrap();
        supervisor.pending_actions.extend(actions);
        supervisor.context.reset(Some(&second_endpoint));
        assert_eq!(supervisor.session.started_at(), old_epoch);
        assert_eq!(supervisor.session.endpoint(), second_endpoint);
        assert_eq!(
            supervisor
                .session
                .engine()
                .shell_vars(&["marker".to_owned()])
                .get("marker")
                .map(String::as_str),
            Some("kept")
        );
        assert_eq!(
            supervisor.context.current().endpoint(),
            Some(supervisor.session.endpoint())
        );

        supervisor
            .session
            .close_transport(SessionEndDetail::Closed)
            .await
            .unwrap();
        first_accept.abort();
        second_accept.abort();
        supervisor.user_state.shutdown().await;
    }

    #[tokio::test]
    async fn connect_handshake_includes_existing_script_gmcp_modules() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("gmcp.luau");
        std::fs::write(&script, r#"gmcp.register("Group")"#).unwrap();
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine.load_script(&script).unwrap();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = listener.local_addr().unwrap().to_string();
        let server = tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let (mut stream, _) = listener.accept().await.unwrap();
            stream.write_all(&[255, 251, 201]).await.unwrap();
            let mut bytes = Vec::new();
            let mut buffer = [0u8; 512];
            let deadline = tokio::time::Instant::now() + tokio::time::Duration::from_secs(5);
            while tokio::time::Instant::now() < deadline {
                match tokio::time::timeout(
                    tokio::time::Duration::from_millis(100),
                    stream.read(&mut buffer),
                )
                .await
                {
                    Ok(Ok(0)) => break,
                    Ok(Ok(read)) => {
                        bytes.extend_from_slice(&buffer[..read]);
                        if bytes
                            .windows(b"\"Group 1\"".len())
                            .any(|w| w == b"\"Group 1\"")
                        {
                            break;
                        }
                    }
                    Ok(Err(_)) => break,
                    Err(_) => {}
                }
            }
            bytes
        });

        let user_config = UserConfig::default();
        let mut runtime_config = RuntimeConfig::default();
        let mut supervisor = Supervisor {
            user_config: &user_config,
            runtime_config: &mut runtime_config,
            target: None,
            session: SessionLifecycle::new(engine, None),
            context: ContextTracker::disconnected(),
            pending_notices: Vec::new(),
            pending_actions: Vec::new(),
            transcript: Transcript::default(),
            play_logs: None,
            user_state: UserStateService::spawn(UserStateOptions::in_memory()),
        };

        supervisor.session.connect(&endpoint).await.unwrap();
        let _ = tokio::time::timeout(
            tokio::time::Duration::from_secs(2),
            supervisor.session.connection_mut().next_event(),
        )
        .await;
        let bytes = tokio::time::timeout(tokio::time::Duration::from_secs(5), server)
            .await
            .unwrap()
            .unwrap();
        assert!(String::from_utf8_lossy(&bytes).contains("\"Group 1\""));

        let _ = supervisor
            .session
            .close_transport(SessionEndDetail::Closed)
            .await;
        supervisor.user_state.shutdown().await;
    }

    #[tokio::test]
    async fn connect_hook_gmcp_registration_reaches_initial_handshake() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("hook.luau");
        std::fs::write(
            &script,
            r#"connection.on_connect(function() gmcp.register("Group") end)"#,
        )
        .unwrap();
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine.load_script(&script).unwrap();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = listener.local_addr().unwrap().to_string();
        let server = tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let (mut stream, _) = listener.accept().await.unwrap();
            stream.write_all(&[255, 251, 201]).await.unwrap();
            let mut bytes = Vec::new();
            let mut buffer = [0u8; 512];
            let deadline = tokio::time::Instant::now() + tokio::time::Duration::from_secs(5);
            while tokio::time::Instant::now() < deadline {
                match tokio::time::timeout(
                    tokio::time::Duration::from_millis(100),
                    stream.read(&mut buffer),
                )
                .await
                {
                    Ok(Ok(0)) => break,
                    Ok(Ok(read)) => {
                        bytes.extend_from_slice(&buffer[..read]);
                        if bytes
                            .windows(b"\"Group 1\"".len())
                            .any(|w| w == b"\"Group 1\"")
                        {
                            break;
                        }
                    }
                    Ok(Err(_)) => break,
                    Err(_) => {}
                }
            }
            bytes
        });

        let user_config = UserConfig::default();
        let mut runtime_config = RuntimeConfig::default();
        let mut supervisor = Supervisor {
            user_config: &user_config,
            runtime_config: &mut runtime_config,
            target: None,
            session: SessionLifecycle::new(engine, None),
            context: ContextTracker::disconnected(),
            pending_notices: Vec::new(),
            pending_actions: Vec::new(),
            transcript: Transcript::default(),
            play_logs: None,
            user_state: UserStateService::spawn(UserStateOptions::in_memory()),
        };
        supervisor.session.connect(&endpoint).await.unwrap();
        let _ = tokio::time::timeout(
            tokio::time::Duration::from_secs(2),
            supervisor.session.connection_mut().next_event(),
        )
        .await;

        let bytes = tokio::time::timeout(tokio::time::Duration::from_secs(5), server)
            .await
            .unwrap()
            .unwrap();
        assert!(String::from_utf8_lossy(&bytes).contains("\"Group 1\""));

        let _ = supervisor
            .session
            .close_transport(SessionEndDetail::Closed)
            .await;
        supervisor.user_state.shutdown().await;
    }

    #[tokio::test]
    async fn connect_reuses_existing_engine() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("marker.luau");
        std::fs::write(&script, "marker = \"kept\"").unwrap();
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine.load_script(&script).unwrap();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = listener.local_addr().unwrap().to_string();
        let accept = tokio::spawn(async move {
            let _ = listener.accept().await;
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        });
        let old_epoch = Instant::now() - std::time::Duration::from_secs(5);
        let user_config = UserConfig::default();
        let mut runtime_config = RuntimeConfig::default();
        let mut supervisor = Supervisor {
            user_config: &user_config,
            runtime_config: &mut runtime_config,
            target: None,
            session: SessionLifecycle::with_started(engine, None, old_epoch),
            context: ContextTracker::disconnected(),
            pending_notices: Vec::new(),
            pending_actions: Vec::new(),
            transcript: Transcript::default(),
            play_logs: None,
            user_state: UserStateService::spawn(UserStateOptions::in_memory()),
        };

        supervisor.session.connect(&endpoint).await.unwrap();

        assert!(supervisor.session.is_connected());
        assert_eq!(supervisor.session.started_at(), old_epoch);
        assert_eq!(
            supervisor
                .session
                .engine()
                .shell_vars(&["marker".to_owned()])
                .get("marker")
                .map(String::as_str),
            Some("kept")
        );

        supervisor
            .session
            .close_transport(SessionEndDetail::Closed)
            .await
            .unwrap();
        accept.abort();
        supervisor.user_state.shutdown().await;
    }
}
