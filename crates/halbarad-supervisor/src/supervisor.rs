use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use halbarad_engine::{Engine, EngineAction, TelnetEngine};
use halbarad_package::SystemGit;
use halbarad_protocol::{ProtocolJournal, SessionEndDetail};
use halbarad_script::ScriptedEngine;
use halbarad_shell::{Notice, Shell, ShellConfig};
use halbarad_transcript::Transcript;
use halbarad_user_state::{ContextTracker, UserStateService};

use super::boxed_error;
use super::commands::CommandCompletion;
use super::config_commands::{
    ConfigLoader, ConfigPreparationInput, PreparedConfigLoadCommand, PreparedConfigReady,
};
use super::connection::{ConnectionSlot, normalize_endpoint};
use super::event_loop;
use super::help;
use super::history::HistoryCoordinator;
use super::job::JobSlot;
use super::lifecycle::LifecycleSlot;
use super::notice::{already_connected_notice, apply_notice};
use super::outcome::ShellOutcome;
use super::scripts::apply_config_load_outcome;
use super::session::SessionLifecycle;

#[derive(Default)]
pub struct SupervisorConfig {
    pub shell: ShellConfig,
    pub scripts: Vec<PathBuf>,
    pub script_root: Option<PathBuf>,
    pub gmcp_modules: Option<Vec<String>>,
    pub config_path: Option<PathBuf>,
    /// Startup/configuration endpoint. Consumed and cleared by the supervisor;
    /// the live endpoint is owned by `SessionLifecycle`.
    pub endpoint: Option<String>,
    /// App home used for package registry/store storage. `None` disables package storage.
    pub package_home: Option<PathBuf>,
}

pub struct Supervisor {
    config: SupervisorConfig,
    config_loader: Option<ConfigLoader>,
    session: SessionLifecycle,
    context: ContextTracker,
    pending_notices: Vec<Notice>,
    pending_actions: Vec<EngineAction>,
    transcript: Transcript,
    user_state: UserStateService,
}

pub struct SupervisorBuilder {
    config: SupervisorConfig,
    journal: Option<Arc<dyn ProtocolJournal>>,
    config_loader: Option<ConfigLoader>,
    startup_notices: Vec<Notice>,
}

impl SupervisorBuilder {
    pub fn with_journal(mut self, journal: Option<Arc<dyn ProtocolJournal>>) -> Self {
        self.journal = journal;
        self
    }

    /// Add notices generated before the shell exists to the startup queue.
    pub fn with_startup_notices(mut self, notices: impl IntoIterator<Item = Notice>) -> Self {
        self.startup_notices.extend(notices);
        self
    }

    pub fn with_config_loader<L>(mut self, loader: L) -> Self
    where
        L: Fn(&Path) -> anyhow::Result<SupervisorConfig> + Send + Sync + 'static,
    {
        self.config_loader = Some(Arc::new(loader));
        self
    }

    pub async fn build(self) -> anyhow::Result<Supervisor> {
        let Self {
            mut config,
            journal,
            config_loader,
            startup_notices,
        } = self;
        let mut engine =
            ScriptedEngine::new(TelnetEngine::new()).map_err(|error| anyhow::anyhow!("{error}"))?;
        engine.set_gmcp_baseline(config.gmcp_modules.as_deref());

        let endpoint = config
            .endpoint
            .take()
            .map(|endpoint| normalize_endpoint(&endpoint));
        let package_error = match config.package_home.clone() {
            Some(home) => match engine.open_package_runtime(home, Arc::new(SystemGit::new())) {
                Ok(()) => None,
                Err(error) => Some(format!("packages failed: {error}")),
            },
            None => None,
        };
        let mut session = SessionLifecycle::new(engine, journal);
        help::apply(&mut config.shell);
        let transcript = Transcript::new(config.shell.transcript_lines)?;
        let mut pending_notices = startup_notices;
        let mut pending_actions = Vec::new();
        if let Some(path) = &config.config_path {
            pending_notices.push(Notice::info(format!("Loaded: {}", path.display())));
        }
        let outcome = session
            .engine_mut()
            .load_startup(&config.scripts, config.script_root.as_deref());
        apply_config_load_outcome(
            outcome,
            session.connection_mut(),
            &mut pending_notices,
            &mut pending_actions,
        )
        .await;
        if let Some(error) = package_error {
            pending_notices.push(Notice::error(error));
        }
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

        Ok(Supervisor {
            config,
            config_loader,
            session,
            context,
            pending_notices,
            pending_actions,
            transcript,
            user_state: UserStateService::spawn(),
        })
    }
}

impl Supervisor {
    pub fn builder(config: SupervisorConfig) -> SupervisorBuilder {
        SupervisorBuilder {
            config,
            journal: None,
            config_loader: None,
            startup_notices: Vec::new(),
        }
    }

    pub async fn run<S: Shell>(mut self) -> anyhow::Result<()> {
        let result = self.run_loop::<S>().await;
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

    #[cfg(test)]
    async fn connect_endpoint(&mut self, new_endpoint: &str) -> Result<(), Notice> {
        if self.session.is_connected() {
            return Err(already_connected_notice(self.session.endpoint()));
        }
        match self.session.connect(new_endpoint).await {
            Ok(actions) => {
                self.pending_actions.extend(actions);
                self.context.reset(Some(new_endpoint));
                Ok(())
            }
            Err(error) => Err(Notice::error(format!("connect failed: {error}"))),
        }
    }

    fn start_connect_transition(&mut self, lifecycle: &mut LifecycleSlot, endpoint: String) {
        if lifecycle.is_busy() {
            self.pending_notices.push(Notice::error(
                lifecycle
                    .busy_message()
                    .unwrap_or_else(|| "lifecycle transition is busy".to_owned()),
            ));
            return;
        }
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
        if lifecycle.is_busy() {
            self.pending_notices.push(Notice::error(
                lifecycle
                    .busy_message()
                    .unwrap_or_else(|| "lifecycle transition is busy".to_owned()),
            ));
            return;
        }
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

    fn handle_show_config(&mut self) {
        match &self.config.config_path {
            Some(path) => self
                .pending_notices
                .push(Notice::info(format!("Config: {}", path.display()))),
            None => self
                .pending_notices
                .push(Notice::warning("no config loaded")),
        }
    }

    fn config_preparation_input(&self, path: PathBuf) -> ConfigPreparationInput {
        ConfigPreparationInput::new(
            path,
            self.config_loader.clone(),
            self.config.package_home.clone(),
            self.session.engine().config_preparation_input(),
        )
    }

    async fn apply_loaded_config<S: Shell>(
        &mut self,
        ui: &mut S,
        prepared: PreparedConfigLoadCommand,
        history: &mut HistoryCoordinator,
    ) -> anyhow::Result<()> {
        let (path, new_config, configured_endpoint, prepared_scripts) = match prepared {
            PreparedConfigLoadCommand::Failed { notice } => {
                self.pending_notices.push(Notice::error(notice));
                return Ok(());
            }
            PreparedConfigLoadCommand::Ready(ready) => {
                let PreparedConfigReady {
                    path,
                    config,
                    configured_endpoint,
                    prepared,
                } = *ready;
                (path, config, configured_endpoint, prepared)
            }
        };

        if self.session.is_connected() {
            if let Some(endpoint) = configured_endpoint.as_deref()
                && endpoint != self.session.endpoint()
            {
                self.pending_notices.push(Notice::info(format!(
                    "config endpoint {endpoint} ignored while connected to {}",
                    self.session.endpoint()
                )));
            }
            let outcome = match self
                .session
                .reload_config_connected(new_config.gmcp_modules.as_deref(), prepared_scripts)
            {
                Ok(outcome) => outcome,
                Err(error) => {
                    self.pending_notices
                        .push(Notice::error(format!("reset failed: {error:#}")));
                    return Ok(());
                }
            };
            self.config = new_config;
            self.transcript
                .set_limits(self.config.shell.transcript_lines)?;
            ui.apply_config(self.config.shell.clone())
                .map_err(boxed_error)?;
            self.pending_notices
                .push(Notice::info(format!("Reloaded: {}", path.display())));
            let mut script_actions = Vec::new();
            apply_config_load_outcome(
                outcome,
                self.session.connection_mut(),
                &mut self.pending_notices,
                &mut script_actions,
            )
            .await;
            self.pending_actions.extend(script_actions);
            self.repoll_shell_vars(ui);
            return Ok(());
        }

        let outcome = match self
            .session
            .reload_config_disconnected(new_config.gmcp_modules.as_deref(), prepared_scripts)
        {
            Ok(outcome) => outcome,
            Err(error) => {
                self.pending_notices
                    .push(Notice::error(format!("engine failed: {error}")));
                return Ok(());
            }
        };
        self.config = new_config;
        self.transcript
            .set_limits(self.config.shell.transcript_lines)?;
        ui.apply_config(self.config.shell.clone())
            .map_err(boxed_error)?;
        self.pending_notices
            .push(Notice::info(format!("Reloaded: {}", path.display())));
        apply_config_load_outcome(
            outcome,
            self.session.connection_mut(),
            &mut self.pending_notices,
            &mut self.pending_actions,
        )
        .await;
        self.repoll_shell_vars(ui);

        let Some(configured_endpoint) = configured_endpoint else {
            return Ok(());
        };

        match self.session.connect(&configured_endpoint).await {
            Ok(actions) => {
                self.pending_actions.extend(actions);
                self.context.reset(Some(&configured_endpoint));
                ui.reset_session(&configured_endpoint, &mut self.transcript)
                    .map_err(boxed_error)?;
                history.sync(ui, self.context.current());
            }
            Err(error) => {
                self.pending_notices
                    .push(Notice::error(format!("connect failed: {error}")));
            }
        }
        Ok(())
    }

    async fn run_loop<S: Shell>(&mut self) -> anyhow::Result<()> {
        let mut history = HistoryCoordinator::new(self.user_state.handle());
        let mut ui = match S::open(
            self.session.endpoint(),
            self.config.shell.clone(),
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
            let mut pending_config = None;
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
                )
                .await?;
                match outcome {
                    ShellOutcome::Quit => break Ok(()),
                    ShellOutcome::ShowConfig => {
                        self.handle_show_config();
                    }
                    ShellOutcome::LoadConfig(path) => {
                        let input = self.config_preparation_input(path);
                        let work = async move {
                            Ok::<_, String>(CommandCompletion::Config(input.prepare().await))
                        };
                        if let Err(error) = jobs.try_start("config reload", work) {
                            self.pending_notices
                                .push(Notice::error(error.into_message()));
                        }
                    }
                    ShellOutcome::ConfigLoaded(prepared) => {
                        if lifecycle.is_busy() {
                            pending_config = Some(prepared);
                        } else {
                            self.apply_loaded_config(&mut ui, prepared, &mut history)
                                .await?;
                        }
                    }
                    ShellOutcome::Connect(new_endpoint) => {
                        let new_endpoint = normalize_endpoint(&new_endpoint);
                        if self.session.is_connected() {
                            self.pending_notices
                                .push(already_connected_notice(self.session.endpoint()));
                        } else {
                            self.start_connect_transition(&mut lifecycle, new_endpoint);
                        }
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
                        if let Some(prepared) = pending_config.take() {
                            self.apply_loaded_config(&mut ui, prepared, &mut history)
                                .await?;
                        }
                    }
                    ShellOutcome::DisconnectFinished { detail, result } => {
                        self.apply_disconnect_finished(&mut ui, detail, result, &mut history)?;
                        if let Some(prepared) = pending_config.take() {
                            self.apply_loaded_config(&mut ui, prepared, &mut history)
                                .await?;
                        }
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

    use halbarad_engine::{Engine, EngineEvent};
    use halbarad_input::{InputLine, InputLineFragment, InputSyntax};
    use halbarad_package::{PackageManager, SystemGit};
    use halbarad_protocol::{ProtocolEvent, TerminalSize};
    use halbarad_script::{PackageLoadState, PackageOperation};
    use halbarad_shell::{PromptEchoPolicy, ShellAction, ShellInput};
    use halbarad_transcript::{LineId, LineKind, Timestamp, TranscriptLine};

    use super::*;
    use crate::connection::connect_owned;
    use crate::package_output::format_package_outcomes;

    async fn execute_package_operation(
        engine: &mut halbarad_script::ScriptedEngine<halbarad_engine::TelnetEngine>,
        operation: PackageOperation,
    ) -> Vec<EngineAction> {
        let prepared = engine.package_preparation_input(operation).prepare().await;
        let (mut outcomes, rollback) = engine.apply_package_preparation(prepared).into_parts();
        if let Some(rollback) = rollback {
            let prepared = rollback.prepare().await;
            outcomes.extend(engine.apply_package_rollback(prepared));
        }
        format_package_outcomes(outcomes)
    }

    #[derive(Default)]
    struct Recorder {
        events: Mutex<Vec<String>>,
        inputs: Mutex<VecDeque<String>>,
        finish_submits: Mutex<Vec<bool>>,
        config_applied: tokio::sync::Notify,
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
        wait_for_config_apply: bool,
        wait_for_connection: bool,
        connected: bool,
    }

    impl Shell for RecordingShell {
        type InputEvent = String;

        fn open(
            endpoint: &str,
            _config: ShellConfig,
            _transcript: &mut halbarad_transcript::Transcript,
        ) -> Result<Self, halbarad_shell::ShellError> {
            let recorder = TEST_RECORDER
                .with(|cell| cell.borrow_mut().take())
                .expect("recorder installed before run");
            recorder.push(format!("open:{endpoint}"));
            Ok(Self {
                recorder,
                wait_for_config_apply: false,
                wait_for_connection: false,
                connected: endpoint != "disconnected",
            })
        }

        fn apply_config(&mut self, config: ShellConfig) -> Result<(), halbarad_shell::ShellError> {
            self.recorder
                .push(format!("apply_config:{}", config.banner));
            self.recorder.config_applied.notify_one();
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
            if self.wait_for_config_apply {
                self.recorder.config_applied.notified().await;
                self.wait_for_config_apply = false;
            }
            if self.wait_for_connection {
                self.recorder.connection_finished.notified().await;
                self.wait_for_connection = false;
            }
            let input = self.recorder.inputs.lock().unwrap().pop_front()?;
            self.wait_for_config_apply = input
                .strip_prefix("/config ")
                .is_some_and(|path| !path.trim().is_empty());
            self.wait_for_connection = input
                .strip_prefix("/connect ")
                .is_some_and(|endpoint| !endpoint.trim().is_empty())
                || (input == "/disconnect" && self.connected);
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
                    if notice.text.starts_with("connect failed: ") {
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
        ) -> Result<(usize, TerminalSize), halbarad_shell::ShellError> {
            Ok((0, TerminalSize { cols: 80, rows: 24 }))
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
    async fn startup_loads_registered_local_package_entries() {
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

        let config = SupervisorConfig {
            package_home: Some(home.path().to_path_buf()),
            ..SupervisorConfig::default()
        };
        let supervisor = Supervisor::builder(config).build().await.unwrap();
        assert!(supervisor.session.engine().package_is_configured());
        assert!(supervisor.session.engine().package_is_loaded("dev-tools"));
        assert_eq!(supervisor.session.engine().scripts().len(), 1);
        assert_eq!(
            supervisor
                .session
                .engine()
                .global_json("pkg_marker")
                .unwrap()
                .unwrap()
                .value,
            serde_json::json!("loaded")
        );
    }

    #[tokio::test]
    async fn malformed_package_registry_is_reported_without_blocking_startup() {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(home.path().join("packages.toml"), "schema = 2\n").unwrap();
        let config = SupervisorConfig {
            package_home: Some(home.path().to_path_buf()),
            ..SupervisorConfig::default()
        };
        let supervisor = Supervisor::builder(config).build().await.unwrap();
        assert!(!supervisor.session.engine().package_is_configured());
        assert!(!supervisor.pending_notices.is_empty());
        assert!(supervisor.session.engine().scripts().is_empty());
    }

    #[tokio::test]
    async fn startup_conflict_warns_skips_package_and_records_load_failure() {
        let home = tempfile::tempdir().unwrap();
        let package = tempfile::tempdir().unwrap();
        std::fs::write(
            package.path().join("halbarad-package.toml"),
            "schema = 1\nscripts = [\"main.luau\", \"extra.luau\"]\n",
        )
        .unwrap();
        let main = package.path().canonicalize().unwrap().join("main.luau");
        let extra = package.path().canonicalize().unwrap().join("extra.luau");
        std::fs::write(&main, "main_loaded = true").unwrap();
        std::fs::write(&extra, "extra_loaded = true").unwrap();
        let mut manager = PackageManager::open(home.path(), Arc::new(SystemGit::new())).unwrap();
        manager
            .add_local(package.path(), Some("dev-tools"))
            .unwrap();
        drop(manager);

        let config = SupervisorConfig {
            scripts: vec![extra.clone()],
            package_home: Some(home.path().to_path_buf()),
            ..SupervisorConfig::default()
        };
        let mut supervisor = Supervisor::builder(config).build().await.unwrap();
        assert_eq!(supervisor.session.engine().scripts().len(), 1);
        assert!(
            supervisor
                .session
                .engine()
                .global_json("main_loaded")
                .unwrap()
                .is_none()
        );
        assert!(supervisor.pending_notices.iter().any(|notice| {
            notice
                .text
                .contains("package dev-tools not loaded: script already loaded:")
                && notice.text.contains(&extra.display().to_string())
                && notice.text.contains("/reset then /packages load dev-tools")
        }));
        assert!(matches!(
            supervisor.session.engine().package_state("dev-tools"),
            PackageLoadState::Failed(reason) if reason.contains("script already loaded:")
        ));
        let actions =
            execute_package_operation(supervisor.session.engine_mut(), PackageOperation::List)
                .await;
        assert!(actions.iter().any(|action| matches!(
            action,
            EngineAction::Notice(text) if text.contains("(load failed)")
        )));
        let actions = execute_package_operation(
            supervisor.session.engine_mut(),
            PackageOperation::Info("dev-tools".to_owned()),
        )
        .await;
        assert!(actions.iter().any(|action| matches!(
            action,
            EngineAction::Notice(text)
                if text.contains("state: load failed: script already loaded:")
        )));

        supervisor.session.reset_script_vm().unwrap();
        let actions = execute_package_operation(
            supervisor.session.engine_mut(),
            PackageOperation::Load("dev-tools".to_owned()),
        )
        .await;
        assert!(actions.iter().any(|action| matches!(
            action,
            EngineAction::Notice(text) if text.starts_with("Loaded: dev-tools (")
        )));
        assert_eq!(supervisor.session.engine().scripts().len(), 2);
    }

    #[tokio::test]
    async fn startup_conflict_between_packages_names_existing_package_identity() {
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

        let config = SupervisorConfig {
            package_home: Some(home.path().to_path_buf()),
            ..SupervisorConfig::default()
        };
        let supervisor = Supervisor::builder(config).build().await.unwrap();
        assert!(supervisor.session.engine().package_is_loaded("alpha"));
        assert_eq!(supervisor.session.engine().scripts().len(), 1);
        let expected = format!("alpha ({})", main.display());
        assert!(supervisor.pending_notices.iter().any(|notice| {
            notice
                .text
                .contains("package beta not loaded: script already loaded:")
                && notice.text.contains(&expected)
        }));
        assert!(matches!(
            supervisor.session.engine().package_state("beta"),
            PackageLoadState::Failed(reason) if reason.contains(&expected)
        ));
    }

    fn test_config(
        config_path: &Path,
        endpoint: Option<String>,
        banner: &str,
        scripts: Vec<PathBuf>,
        gmcp_modules: Option<Vec<String>>,
    ) -> SupervisorConfig {
        let shell = ShellConfig {
            banner: banner.to_owned(),
            ..ShellConfig::default()
        };
        SupervisorConfig {
            shell,
            scripts,
            script_root: config_path.parent().map(Path::to_path_buf),
            gmcp_modules,
            config_path: Some(config_path.to_path_buf()),
            endpoint,
            package_home: None,
        }
    }

    fn run_with_inputs_and_recorder<S: Shell>(
        inputs: impl IntoIterator<Item = String>,
        loader: impl Fn(&Path) -> anyhow::Result<SupervisorConfig> + Send + Sync + 'static,
    ) -> (Vec<String>, Arc<Recorder>) {
        let recorder = install_recorder(inputs);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            Supervisor::builder(SupervisorConfig::default())
                .with_config_loader(loader)
                .build()
                .await
                .unwrap()
                .run::<S>()
                .await
                .unwrap();
        });
        TEST_RECORDER.with(|cell| *cell.borrow_mut() = None);
        let events = recorder.events();
        (events, recorder)
    }

    fn run_with_inputs<S: Shell>(
        inputs: impl IntoIterator<Item = String>,
        loader: impl Fn(&Path) -> anyhow::Result<SupervisorConfig> + Send + Sync + 'static,
    ) -> Vec<String> {
        run_with_inputs_and_recorder::<S>(inputs, loader).0
    }

    #[test]
    fn supervisor_drives_one_recording_shell_through_config_and_disconnect() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("shell.toml");
        let loader_config = config.clone();
        let loader = move |requested: &Path| {
            assert_eq!(requested, loader_config.as_path());
            Ok(test_config(
                &loader_config,
                None,
                "B ${endpoint}",
                Vec::new(),
                None,
            ))
        };
        let events = run_with_inputs::<RecordingShell>(
            [
                format!("/config {}", config.display()),
                "/config".to_owned(),
                "/disconnect".to_owned(),
                "/quit".to_owned(),
            ],
            loader,
        );

        assert_eq!(
            events,
            [
                "open:disconnected".to_owned(),
                "clear_history".to_owned(),
                "apply_config:B ${endpoint}".to_owned(),
                format!("notice:Reloaded: {}", config.display()),
                format!("notice:Config: {}", config.display()),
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
        Supervisor::builder(SupervisorConfig::default())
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
            |_| panic!("config loader must not run for /connect"),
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

    #[test]
    fn reset_runs_inline_and_finalizes_local_submission() {
        let (events, recorder) = run_with_inputs_and_recorder::<RecordingShell>(
            ["/reset".to_owned(), "/quit".to_owned()],
            |_| panic!("config loader must not run for /reset"),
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
        let recorder = install_recorder(["look;/config".to_owned(), "/quit".to_owned()]);
        let config = SupervisorConfig {
            endpoint: Some(endpoint),
            ..SupervisorConfig::default()
        };
        Supervisor::builder(config)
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
        let events = recorder.events();
        assert!(
            events
                .iter()
                .any(|event| event == "notice:no config loaded"),
            "{events:?}"
        );
        assert_eq!(recorder.finish_submits(), [true, false]);
    }

    #[test]
    fn bare_config_without_loaded_path_reports_notice_only() {
        let events =
            run_with_inputs::<RecordingShell>(["/config".to_owned(), "/quit".to_owned()], |_| {
                panic!("config loader must not run for bare /config")
            });

        assert_eq!(
            events,
            [
                "open:disconnected".to_owned(),
                "clear_history".to_owned(),
                "notice:no config loaded".to_owned(),
                "finish".to_owned(),
            ]
        );
    }

    #[test]
    fn failed_config_endpoint_orders_notices_and_skips_reset() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = listener.local_addr().unwrap().to_string();
        drop(listener);
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("script.luau");
        std::fs::write(&script, r#"print("script output\n")"#).unwrap();
        let config = dir.path().join("shell.toml");
        let loader_config = config.clone();
        let loader_script = script.clone();
        let loader_endpoint = endpoint.clone();
        let loader = move |requested: &Path| {
            assert_eq!(requested, loader_config.as_path());
            Ok(test_config(
                &loader_config,
                Some(loader_endpoint.clone()),
                "B ${endpoint}",
                vec![loader_script.clone()],
                None,
            ))
        };
        let events = run_with_inputs::<RecordingShell>(
            [format!("/config {}", config.display()), "/quit".to_owned()],
            loader,
        );

        assert_eq!(
            &events[..3],
            [
                "open:disconnected",
                "clear_history",
                "apply_config:B ${endpoint}"
            ]
        );
        let reloaded = events
            .iter()
            .position(|event| event.starts_with("notice:Reloaded: "))
            .expect("Reloaded notice");
        let script_output = events
            .iter()
            .position(|event| event == "script:script output")
            .expect("script output stream");
        let loaded = events
            .iter()
            .position(|event| event == "notice:Loaded: script.luau")
            .expect("script loaded notice");
        let failed = events
            .iter()
            .position(|event| event.starts_with("notice:connect failed: "))
            .expect("connect failed notice");
        assert!(reloaded < loaded && loaded < failed && failed < script_output);
        assert!(
            !events
                .iter()
                .any(|event| event.starts_with("reset_session:"))
        );
        assert_eq!(
            events
                .iter()
                .filter(|event| *event == "clear_history")
                .count(),
            1
        );
        assert_eq!(events.last().map(String::as_str), Some("finish"));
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
        let mut supervisor = Supervisor {
            config: SupervisorConfig::default(),
            config_loader: None,
            session: SessionLifecycle::with_started(engine, None, old_epoch),
            context: ContextTracker::disconnected(),
            pending_notices: Vec::new(),
            pending_actions: Vec::new(),
            transcript: Transcript::default(),
            user_state: UserStateService::spawn(),
        };

        assert!(supervisor.connect_endpoint(&unreachable).await.is_err());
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

        supervisor.connect_endpoint(&first_endpoint).await.unwrap();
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

        let rejected = supervisor
            .connect_endpoint(&second_endpoint)
            .await
            .unwrap_err();
        assert_eq!(
            rejected.text,
            format!("already connected to {first_endpoint}; disconnect first")
        );

        let close_result = supervisor
            .session
            .prepare_disconnect(SessionEndDetail::Closed)
            .await;
        supervisor.session.apply_disconnected(close_result);
        supervisor.context.reset(None);

        supervisor.connect_endpoint(&second_endpoint).await.unwrap();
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

        let mut supervisor = Supervisor {
            config: SupervisorConfig::default(),
            config_loader: None,
            session: SessionLifecycle::new(engine, None),
            context: ContextTracker::disconnected(),
            pending_notices: Vec::new(),
            pending_actions: Vec::new(),
            transcript: Transcript::default(),
            user_state: UserStateService::spawn(),
        };

        supervisor.connect_endpoint(&endpoint).await.unwrap();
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

        let mut supervisor = Supervisor {
            config: SupervisorConfig::default(),
            config_loader: None,
            session: SessionLifecycle::new(engine, None),
            context: ContextTracker::disconnected(),
            pending_notices: Vec::new(),
            pending_actions: Vec::new(),
            transcript: Transcript::default(),
            user_state: UserStateService::spawn(),
        };
        supervisor.connect_endpoint(&endpoint).await.unwrap();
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
    async fn connected_config_load_keeps_connection_and_routes_runtime_hook_actions() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("marker.luau");
        std::fs::write(
            &script,
            r#"
                gmcp.register("Group")
                send("load-send")
                connection.on_connect(function()
                    send("connect-send")
                    notify("connect-body")
                    completions.replace_hints({ { text = "connect-hint" } })
                end)
                gmcp.on_ready(function()
                    send("ready-send")
                    notify("ready-body")
                    completions.replace_hints({ { text = "ready-hint" } })
                end)
            "#,
        )
        .unwrap();
        let config_path = dir.path().join("profile.toml");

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

        let mut connection = connect_owned(endpoint.clone(), None, Some(Vec::new()))
            .await
            .unwrap();
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        loop {
            let event =
                tokio::time::timeout(tokio::time::Duration::from_secs(2), connection.next_event())
                    .await
                    .unwrap()
                    .unwrap();
            let ready = matches!(event, ProtocolEvent::GmcpReady { .. });
            engine.apply(EngineEvent::Connection(event));
            if ready {
                break;
            }
        }
        engine.connection_connected();

        let loader_script = script.clone();
        let loader_config = config_path.clone();
        let loader = move |requested: &Path| {
            assert_eq!(requested, loader_config.as_path());
            Ok(test_config(
                &loader_config,
                Some("ignored.example:4242".to_owned()),
                "MUTATED",
                vec![loader_script.clone()],
                None,
            ))
        };
        let mut supervisor = Supervisor {
            config: SupervisorConfig::default(),
            config_loader: Some(Arc::new(loader)),
            session: SessionLifecycle::from_parts_for_test(
                endpoint.clone(),
                connection,
                None,
                engine,
                Instant::now(),
            ),
            context: ContextTracker::disconnected(),
            pending_notices: Vec::new(),
            pending_actions: Vec::new(),
            transcript: Transcript::default(),
            user_state: UserStateService::spawn(),
        };
        let mut shell = RecordingShell {
            recorder: Arc::new(Recorder::default()),
            wait_for_config_apply: false,
            wait_for_connection: false,
            connected: false,
        };

        let mut history = HistoryCoordinator::new(supervisor.user_state.handle());
        let prepared = supervisor
            .config_preparation_input(config_path.clone())
            .prepare()
            .await;
        supervisor
            .apply_loaded_config(&mut shell, prepared, &mut history)
            .await
            .unwrap();
        assert!(supervisor.session.is_connected());
        assert_eq!(supervisor.session.endpoint(), endpoint);
        let notices = supervisor
            .pending_notices
            .iter()
            .map(|notice| notice.text.as_str())
            .collect::<Vec<_>>();
        assert!(notices.iter().any(|text| text.starts_with("Reloaded: ")));
        assert!(
            notices
                .iter()
                .any(|text| { text.contains("ignored.example:4242") && text.contains(&endpoint) })
        );
        assert!(notices.contains(&"script send ignored during config load: load-send"));
        assert!(notices.contains(&"Loaded: marker.luau"));
        assert!(
            !notices
                .iter()
                .any(|text| text.contains("connect-send") || text.contains("ready-send"))
        );
        assert_eq!(
            supervisor.pending_actions,
            [
                EngineAction::ClearCharacter,
                EngineAction::SubmitInput("connect-send".to_owned()),
                EngineAction::Notify {
                    title: None,
                    body: "connect-body".to_owned(),
                },
                EngineAction::ReplaceHints(vec![halbarad_engine::CompletionHint {
                    text: "connect-hint".to_owned(),
                    commands: Vec::new(),
                }]),
                EngineAction::SubmitInput("ready-send".to_owned()),
                EngineAction::Notify {
                    title: None,
                    body: "ready-body".to_owned(),
                },
                EngineAction::ReplaceHints(vec![halbarad_engine::CompletionHint {
                    text: "ready-hint".to_owned(),
                    commands: Vec::new(),
                }]),
                EngineAction::SendGmcp(
                    "Core.Supports.Set [\"Core 1\",\"Char 1\",\"Room 1\",\"Group 1\"]".to_owned(),
                ),
            ]
        );

        let mut jobs = JobSlot::<CommandCompletion>::new();
        let mut lifecycle = LifecycleSlot::new();
        let outcome = event_loop::run(
            &mut shell,
            &mut supervisor.session,
            &mut supervisor.context,
            &mut history,
            &mut jobs,
            &mut lifecycle,
            &mut supervisor.pending_actions,
            &mut supervisor.transcript,
        )
        .await
        .unwrap();
        assert!(matches!(outcome, ShellOutcome::Quit));
        assert!(supervisor.pending_actions.is_empty());

        let bytes = tokio::time::timeout(tokio::time::Duration::from_secs(5), server)
            .await
            .unwrap()
            .unwrap();
        let bytes = String::from_utf8_lossy(&bytes);
        assert!(bytes.contains("Core.Supports.Set [\"Core 1\",\"Char 1\",\"Room 1\",\"Group 1\"]"));
        assert!(bytes.contains("connect-send"));
        assert!(bytes.contains("ready-send"));

        supervisor
            .session
            .close_transport(SessionEndDetail::Closed)
            .await
            .unwrap();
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
        let mut supervisor = Supervisor {
            config: SupervisorConfig::default(),
            config_loader: None,
            session: SessionLifecycle::with_started(engine, None, old_epoch),
            context: ContextTracker::disconnected(),
            pending_notices: Vec::new(),
            pending_actions: Vec::new(),
            transcript: Transcript::default(),
            user_state: UserStateService::spawn(),
        };

        supervisor.connect_endpoint(&endpoint).await.unwrap();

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

    #[test]
    fn config_endpoint_success_resets_session_before_history_clear() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("script.luau");
        std::fs::write(&script, r#"print("script output\n")"#).unwrap();
        let config = dir.path().join("shell.toml");
        let recorder =
            install_recorder([format!("/config {}", config.display()), "/quit".to_owned()]);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let endpoint = runtime.block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let endpoint = listener.local_addr().unwrap().to_string();
            let loader_config = config.clone();
            let loader_script = script.clone();
            let loader_endpoint = endpoint.clone();
            let loader = move |requested: &Path| {
                assert_eq!(requested, loader_config.as_path());
                Ok(test_config(
                    &loader_config,
                    Some(loader_endpoint.clone()),
                    "B ${endpoint}",
                    vec![loader_script.clone()],
                    None,
                ))
            };
            let accept = tokio::spawn(async move {
                let _ = listener.accept().await;
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            });
            Supervisor::builder(SupervisorConfig::default())
                .with_config_loader(loader)
                .build()
                .await
                .unwrap()
                .run::<RecordingShell>()
                .await
                .unwrap();
            accept.abort();
            endpoint
        });
        TEST_RECORDER.with(|cell| *cell.borrow_mut() = None);

        let events = recorder.events();
        let apply = events
            .iter()
            .position(|event| event == "apply_config:B ${endpoint}")
            .expect("apply_config");
        let reset = events
            .iter()
            .position(|event| event == &format!("reset_session:{endpoint}"))
            .expect("reset_session");
        let clear = events
            .iter()
            .rposition(|event| event == "clear_history")
            .expect("history clear");
        assert!(apply < reset && reset < clear);
        let reloaded = events
            .iter()
            .position(|event| event.starts_with("notice:Reloaded: "))
            .expect("Reloaded notice");
        assert!(clear < reloaded);
        assert_eq!(events.iter().filter(|event| *event == "finish").count(), 1);
        assert_eq!(
            events
                .iter()
                .filter(|event| event.starts_with("open:"))
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn load_config_updates_transcript_limits_and_preserves_history() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("profile.toml");
        let loader_path = config_path.clone();
        let loader = move |requested: &Path| {
            assert_eq!(requested, loader_path.as_path());
            let mut config = test_config(&loader_path, None, "B", Vec::new(), None);
            config.shell.transcript_lines = 2;
            Ok(config)
        };
        let mut supervisor = Supervisor::builder(SupervisorConfig::default())
            .with_config_loader(loader)
            .build()
            .await
            .unwrap();
        let timestamp = Timestamp::from_unix_millis(42);
        supervisor
            .transcript
            .push_at(
                TranscriptLine::new("one", LineKind::ServerOutput),
                timestamp,
            )
            .unwrap();
        supervisor
            .transcript
            .push_at(
                TranscriptLine::new("two", LineKind::ServerOutput),
                timestamp,
            )
            .unwrap();

        let mut shell = RecordingShell {
            recorder: Arc::new(Recorder::default()),
            wait_for_config_apply: false,
            wait_for_connection: false,
            connected: false,
        };
        let mut history = HistoryCoordinator::new(supervisor.user_state.handle());
        let prepared = supervisor
            .config_preparation_input(config_path)
            .prepare()
            .await;
        supervisor
            .apply_loaded_config(&mut shell, prepared, &mut history)
            .await
            .unwrap();

        assert_eq!(supervisor.transcript.max_lines(), 2);
        let lines = supervisor.transcript.lines().collect::<Vec<_>>();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].text(), "one");
        assert_eq!(lines[0].id().map(LineId::get), Some(1));
        assert_eq!(lines[0].timestamp(), Some(timestamp));
        assert_eq!(lines[1].text(), "two");
        assert_eq!(lines[1].id().map(LineId::get), Some(2));
        supervisor.user_state.shutdown().await;
    }
}
