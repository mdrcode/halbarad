use halbarad_engine::EngineAction;
use halbarad_script::{PackageOperation, PreparedPackageOperation, ScriptedEngine};
use halbarad_slash_commands::{Command, PackageCommand, UpdateTarget};

use crate::commands::{CommandCompletion, usage_action};
use crate::job::JobSlot;

pub(crate) fn is_background_command(args: &str) -> bool {
    PackageCommand::parse(args).is_ok()
}

pub(crate) fn handle_packages<E>(
    args: &str,
    host: &mut ScriptedEngine<E>,
    jobs: &mut JobSlot<CommandCompletion>,
) -> Vec<EngineAction> {
    let command = match PackageCommand::parse(args) {
        Ok(command) => command,
        Err(_) => return vec![usage_action(Command::Packages)],
    };
    let input = host.package_preparation_input(operation(command));
    let work = async move { Ok::<_, String>(CommandCompletion::Packages(input.prepare().await)) };
    match jobs.try_start("package operation", work) {
        Ok(()) => Vec::new(),
        Err(error) => vec![EngineAction::Error(error.into_message())],
    }
}

pub(crate) fn apply_package_completion<E>(
    prepared: PreparedPackageOperation,
    host: &mut ScriptedEngine<E>,
) -> Vec<EngineAction> {
    host.apply_package_preparation(prepared)
        .into_iter()
        .map(EngineAction::from)
        .collect()
}

fn operation(command: PackageCommand) -> PackageOperation {
    match command {
        PackageCommand::List => PackageOperation::List,
        PackageCommand::Info(alias) => PackageOperation::Info(alias),
        PackageCommand::Add { source, alias } => PackageOperation::Add { source, alias },
        PackageCommand::AddLocal { path, alias } => PackageOperation::AddLocal { path, alias },
        PackageCommand::Remove(alias) => PackageOperation::Remove(alias),
        PackageCommand::Check(alias) => PackageOperation::Check(alias),
        PackageCommand::Update(UpdateTarget::Alias(alias)) => PackageOperation::Update(Some(alias)),
        PackageCommand::Update(UpdateTarget::All) => PackageOperation::Update(None),
        PackageCommand::Load(alias) => PackageOperation::Load(alias),
        PackageCommand::Reload(alias) => PackageOperation::Reload(alias),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use halbarad_engine::TelnetEngine;
    use halbarad_package::{PackageManager, SystemGit};
    use halbarad_script::{PackageLoadState, ScriptedEngine};

    use super::*;
    use crate::commands::CommandCompletion;
    use crate::job::JobSlot;

    #[tokio::test]
    async fn parses_dispatches_and_lists_package_commands() {
        let home = tempfile::tempdir().unwrap();
        let package = tempfile::tempdir().unwrap();
        std::fs::write(
            package.path().join("halbarad-package.toml"),
            "schema = 1\nscripts = [\"main.luau\"]\n",
        )
        .unwrap();
        std::fs::write(package.path().join("main.luau"), "marker = 1").unwrap();

        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine
            .open_package_runtime(home.path().to_path_buf(), Arc::new(SystemGit::new()))
            .unwrap();
        let mut jobs = JobSlot::<CommandCompletion>::new();

        assert_eq!(
            handle_packages("bogus", &mut engine, &mut jobs),
            [EngineAction::Warning(format!(
                "usage: {}",
                Command::Packages.usage()
            ))]
        );

        let actions = handle_packages(
            &format!("add-local {} as dev", package.path().display()),
            &mut engine,
            &mut jobs,
        );
        assert!(actions.is_empty());
        assert!(jobs.is_busy());
        let completion = jobs.completion().await.unwrap();
        let CommandCompletion::Packages(prepared) = completion else {
            panic!("expected package completion");
        };
        let actions = apply_package_completion(prepared, &mut engine);
        assert!(actions.iter().any(|action| matches!(
            action,
            EngineAction::Notice(text) if text.starts_with("Loaded: dev (")
        )));
        assert!(!jobs.is_busy());
        assert!(engine.package_is_loaded("dev"));

        let actions = handle_packages("", &mut engine, &mut jobs);
        assert!(actions.is_empty());
        assert!(jobs.is_busy());
        let completion = jobs.completion().await.unwrap();
        let CommandCompletion::Packages(prepared) = completion else {
            panic!("expected package completion");
        };
        let actions = apply_package_completion(prepared, &mut engine);
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Notice(text)] if text.starts_with("dev local ") && text.contains("(loaded)")
        ));
        assert!(!jobs.is_busy());
    }

    #[tokio::test]
    async fn failed_add_local_leaves_registered_failed_package() {
        let home = tempfile::tempdir().unwrap();
        let package = tempfile::tempdir().unwrap();
        std::fs::write(
            package.path().join("halbarad-package.toml"),
            "schema = 1\nscripts = [\"main.luau\"]\n",
        )
        .unwrap();
        std::fs::write(package.path().join("main.luau"), "function (").unwrap();

        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine
            .open_package_runtime(home.path().to_path_buf(), Arc::new(SystemGit::new()))
            .unwrap();
        let mut jobs = JobSlot::<CommandCompletion>::new();

        let actions = handle_packages(
            &format!("add-local {} as broken", package.path().display()),
            &mut engine,
            &mut jobs,
        );
        assert!(actions.is_empty());
        let completion = jobs.completion().await.unwrap();
        let CommandCompletion::Packages(prepared) = completion else {
            panic!("expected package completion");
        };
        let actions = apply_package_completion(prepared, &mut engine);
        assert!(actions.iter().any(|action| matches!(
            action,
            EngineAction::Error(text) if text.contains("load failed for broken")
        )));
        assert!(!jobs.is_busy());
        assert!(!engine.package_is_loaded("broken"));
        assert!(matches!(
            engine.package_state("broken"),
            PackageLoadState::Failed(_)
        ));
        assert!(
            PackageManager::open(home.path().to_path_buf(), Arc::new(SystemGit::new()))
                .unwrap()
                .has_alias("broken")
        );
    }

    #[tokio::test]
    async fn package_prepare_reads_script_sources_before_apply() {
        let home = tempfile::tempdir().unwrap();
        let package = tempfile::tempdir().unwrap();
        std::fs::write(
            package.path().join("halbarad-package.toml"),
            "schema = 1\nscripts = [\"main.luau\"]\n",
        )
        .unwrap();
        let script = package.path().join("main.luau");
        std::fs::write(&script, "package_prepared = 5").unwrap();

        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine
            .open_package_runtime(home.path().to_path_buf(), Arc::new(SystemGit::new()))
            .unwrap();
        let mut jobs = JobSlot::<CommandCompletion>::new();

        let actions = handle_packages(
            &format!("add-local {} as prepared", package.path().display()),
            &mut engine,
            &mut jobs,
        );
        assert!(actions.is_empty());
        let completion = jobs.completion().await.unwrap();
        let CommandCompletion::Packages(prepared) = completion else {
            panic!("expected package completion");
        };
        std::fs::remove_file(&script).unwrap();
        let actions = apply_package_completion(prepared, &mut engine);
        assert!(actions.iter().any(|action| matches!(
            action,
            EngineAction::Notice(text) if text.starts_with("Loaded: prepared (")
        )));
        assert_eq!(
            engine
                .global_json("package_prepared")
                .unwrap()
                .unwrap()
                .value,
            serde_json::json!(5)
        );
    }
}
