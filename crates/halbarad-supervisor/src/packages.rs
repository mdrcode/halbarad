use halbarad_engine::{EngineAction, TelnetEngine};
use halbarad_package::PackageManager;
use halbarad_package::runtime::{
    self as package_commands, PackagePreparation, PackageRuntimeState,
};
use halbarad_script::ScriptedEngine;
use halbarad_slash_commands::{Command, PackageCommand};

use super::job::SupervisorJob;

const BUSY_ERROR: &str = "another package operation is in progress; wait for it to finish";

/// Package command policy over the supervisor's single-flight job slot.
pub(super) struct PackageJobs {
    job: SupervisorJob<PackagePreparation>,
}

impl PackageJobs {
    pub(super) fn new() -> Self {
        Self {
            job: SupervisorJob::new(),
        }
    }

    /// Submit any `/packages` command through the same background job path.
    /// Returns immediate actions for usage errors or an already-active job.
    pub(super) fn submit(
        &mut self,
        args: &str,
        manager: Option<PackageManager>,
    ) -> Vec<EngineAction> {
        let command = match PackageCommand::parse(args) {
            Ok(command) => command,
            Err(()) => return vec![EngineAction::Usage(Command::Packages)],
        };
        match self
            .job
            .start(async move { package_commands::prepare(command, manager).await })
        {
            Ok(()) => Vec::new(),
            Err(_) => vec![EngineAction::Error(BUSY_ERROR.to_owned())],
        }
    }

    pub(super) fn job_mut(&mut self) -> &mut SupervisorJob<PackagePreparation> {
        &mut self.job
    }

    pub(super) fn complete(&mut self) {
        self.job.cancel();
    }
}

pub(super) fn apply_prepared(
    prepared: PackagePreparation,
    manager: &mut Option<PackageManager>,
    session: &mut ScriptedEngine<TelnetEngine>,
    loaded_packages: &mut PackageRuntimeState,
) -> Vec<EngineAction> {
    package_commands::apply(prepared, manager, session, loaded_packages)
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::future::Future;
    use std::io;
    use std::path::Path;
    use std::pin::Pin;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use halbarad_engine::{EngineAction, TelnetEngine};
    use halbarad_input::{InputLine, InputLineFragment};
    use halbarad_package::runtime::PackageRuntimeState;
    use halbarad_package::{GitBackend, PackageManager, Registry, SystemGit};
    use halbarad_protocol::TerminalSize;
    use halbarad_shell::{PromptEchoPolicy, Shell, ShellAction, ShellConfig, ShellInput};
    use halbarad_transcript::Transcript;
    use halbarad_user_state::ContextTracker;
    use tokio::sync::Notify;

    use super::*;
    use crate::event_loop;
    use crate::history::HistoryCoordinator;
    use crate::outcome::ShellOutcome;
    use crate::session::SessionLifecycle;

    struct BlockingGit {
        commit: String,
        started: Arc<Notify>,
    }

    impl GitBackend for BlockingGit {
        fn check_version<'a>(
            &'a self,
        ) -> Pin<Box<dyn Future<Output = halbarad_package::Result<()>> + Send + 'a>> {
            Box::pin(async { Ok(()) })
        }

        fn ls_remote_default_commit<'a>(
            &'a self,
            _source: &'a str,
        ) -> Pin<Box<dyn Future<Output = halbarad_package::Result<String>> + Send + 'a>> {
            let commit = self.commit.clone();
            Box::pin(async move { Ok(commit) })
        }

        fn fetch_commit<'a>(
            &'a self,
            _source: &'a str,
            _mirror: &'a Path,
            _commit: &'a str,
        ) -> Pin<Box<dyn Future<Output = halbarad_package::Result<()>> + Send + 'a>> {
            Box::pin(async move {
                self.started.notify_one();
                std::future::pending::<()>().await;
                Ok(())
            })
        }

        fn checkout_commit<'a>(
            &'a self,
            _mirror: &'a Path,
            _commit: &'a str,
            _destination: &'a Path,
        ) -> Pin<Box<dyn Future<Output = halbarad_package::Result<()>> + Send + 'a>> {
            Box::pin(async { Err("unexpected checkout".into()) })
        }
    }

    struct TestShell {
        inputs: VecDeque<String>,
        wait_when_empty: bool,
    }

    impl Shell for TestShell {
        type InputEvent = String;

        fn open(
            _endpoint: &str,
            _config: ShellConfig,
            _transcript: &mut Transcript,
        ) -> Result<Self, halbarad_shell::ShellError> {
            unreachable!("tests drive event_loop directly")
        }

        fn apply_config(&mut self, _config: ShellConfig) -> Result<(), halbarad_shell::ShellError> {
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
            if self.wait_when_empty {
                std::future::pending().await
            } else {
                None
            }
        }

        fn apply_action(
            &mut self,
            _action: ShellAction,
            _transcript: &mut Transcript,
        ) -> Result<(), halbarad_shell::ShellError> {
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

    fn test_parts() -> (
        SessionLifecycle,
        ContextTracker,
        HistoryCoordinator,
        halbarad_user_state::UserStateService,
    ) {
        let service = halbarad_user_state::UserStateService::spawn();
        let history = HistoryCoordinator::new(service.handle());
        (
            SessionLifecycle::with_started(
                ScriptedEngine::new(TelnetEngine::new()).unwrap(),
                None,
                Instant::now(),
            ),
            ContextTracker::disconnected(),
            history,
            service,
        )
    }

    #[tokio::test]
    async fn package_result_wakes_event_loop_and_applies_uniformly() {
        let home = tempfile::tempdir().unwrap();
        let package = tempfile::tempdir().unwrap();
        std::fs::write(
            package.path().join("halbarad-package.toml"),
            "schema = 1\nscripts = [\"main.luau\"]\n",
        )
        .unwrap();
        std::fs::write(package.path().join("main.luau"), "marker = 1").unwrap();
        let mut manager = Some(
            PackageManager::open(home.path().to_path_buf(), Arc::new(SystemGit::new())).unwrap(),
        );
        let mut jobs = PackageJobs::new();
        assert!(
            jobs.submit(
                &format!("add-local {} as dev", package.path().display()),
                manager.clone(),
            )
            .is_empty()
        );

        let (mut session, mut context, mut history, service) = test_parts();
        let loaded = PackageRuntimeState::default();
        let mut actions = Vec::new();
        let mut transcript = Transcript::default();
        let mut shell = TestShell {
            inputs: VecDeque::new(),
            wait_when_empty: true,
        };
        let outcome = tokio::time::timeout(
            Duration::from_secs(1),
            event_loop::run(
                &mut shell,
                &mut session,
                &mut context,
                &mut history,
                &loaded,
                &mut actions,
                jobs.job_mut(),
                &mut transcript,
            ),
        )
        .await
        .unwrap()
        .unwrap();
        let ShellOutcome::PackageResult(prepared) = outcome else {
            panic!("expected package result outcome");
        };
        jobs.complete();

        let mut loaded = PackageRuntimeState::default();
        let actions = apply_prepared(prepared, &mut manager, session.engine_mut(), &mut loaded);
        assert!(actions.iter().any(|action| matches!(
            action,
            EngineAction::Notice(text) if text.starts_with("Loaded: dev (")
        )));
        assert!(loaded.is_loaded("dev"));
        service.shutdown().await;
    }

    #[tokio::test]
    async fn blocking_package_job_keeps_event_loop_responsive_and_aborts_cleanly() {
        let home = tempfile::tempdir().unwrap();
        let started = Arc::new(Notify::new());
        let manager = Some(
            PackageManager::open(
                home.path().to_path_buf(),
                Arc::new(BlockingGit {
                    commit: "0123456789abcdef0123456789abcdef01234567".to_owned(),
                    started: Arc::clone(&started),
                }),
            )
            .unwrap(),
        );
        let mut jobs = PackageJobs::new();
        assert!(
            jobs.submit("add https://example.test/acme/tools", manager.clone())
                .is_empty()
        );
        tokio::time::timeout(Duration::from_secs(1), started.notified())
            .await
            .unwrap();
        assert!(matches!(
            jobs.submit("", manager.clone()).as_slice(),
            [EngineAction::Error(text)]
                if text.contains("another package operation is in progress")
        ));

        let (mut session, mut context, mut history, service) = test_parts();
        let loaded = PackageRuntimeState::default();
        let mut actions = Vec::new();
        let mut transcript = Transcript::default();
        let mut shell = TestShell {
            inputs: VecDeque::from(["/quit".to_owned()]),
            wait_when_empty: false,
        };
        let outcome = tokio::time::timeout(
            Duration::from_secs(1),
            event_loop::run(
                &mut shell,
                &mut session,
                &mut context,
                &mut history,
                &loaded,
                &mut actions,
                jobs.job_mut(),
                &mut transcript,
            ),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(matches!(outcome, ShellOutcome::Quit));

        drop(jobs);
        let lock_path = manager.as_ref().unwrap().paths().lock_path();
        let mut released = false;
        for _ in 0..100 {
            let file = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(&lock_path)
                .unwrap();
            if file.try_lock().is_ok() {
                released = true;
                drop(file);
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(released, "package lock remained held after cancellation");
        assert!(
            Registry::load(&home.path().join("packages.toml"))
                .unwrap()
                .git
                .is_empty()
        );
        service.shutdown().await;
    }
}
