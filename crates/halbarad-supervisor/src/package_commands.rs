use halbarad_engine::EngineAction;
use halbarad_script::{PackageOperation, ScriptedEngine};
use halbarad_slash_commands::{Command, PackageCommand, UpdateTarget};

use crate::commands::usage_action;
use crate::package_output::format_package_outcomes;

pub fn handle_packages<E>(args: &str, host: &mut ScriptedEngine<E>) -> Vec<EngineAction> {
    let command = match PackageCommand::parse(args) {
        Ok(command) => command,
        Err(()) => return vec![usage_action(Command::Packages)],
    };
    format_package_outcomes(host.execute_package_operation(operation(command)))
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
    use halbarad_package::SystemGit;
    use halbarad_script::ScriptedEngine;

    use super::*;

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

        assert_eq!(
            handle_packages("bogus", &mut engine),
            [EngineAction::Warning(format!(
                "usage: {}",
                Command::Packages.usage()
            ))]
        );

        let actions = handle_packages(
            &format!("add-local {} as dev", package.path().display()),
            &mut engine,
        );
        assert!(actions.is_empty());
        let result = engine.wait_package_job().await;
        let actions = format_package_outcomes(engine.finish_package_job(result));
        assert!(actions.iter().any(|action| matches!(
            action,
            EngineAction::Notice(text) if text.starts_with("Loaded: dev (")
        )));
        assert!(engine.package_is_loaded("dev"));

        let actions = handle_packages("", &mut engine);
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Notice(text)] if text.starts_with("dev local ") && text.contains("(loaded)")
        ));
    }
}
