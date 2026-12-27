use halbarad_engine::EngineAction;
use halbarad_engine::TelnetEngine;
use halbarad_package::{PackageRequest, PackageRuntime};
use halbarad_script::ScriptedEngine;

use crate::{Command, PackageCommand, UpdateTarget, usage_action};

pub fn handle_packages(
    args: &str,
    runtime: &mut PackageRuntime,
    engine: &mut ScriptedEngine<TelnetEngine>,
) -> Vec<EngineAction> {
    let command = match PackageCommand::parse(args) {
        Ok(command) => command,
        Err(()) => return vec![usage_action(Command::Packages)],
    };
    runtime.execute(request(command), engine)
}

fn request(command: PackageCommand) -> PackageRequest {
    match command {
        PackageCommand::List => PackageRequest::List,
        PackageCommand::Info(alias) => PackageRequest::Info(alias),
        PackageCommand::Add { source, alias } => PackageRequest::Add { source, alias },
        PackageCommand::AddLocal { path, alias } => PackageRequest::AddLocal { path, alias },
        PackageCommand::Remove(alias) => PackageRequest::Remove(alias),
        PackageCommand::Check(alias) => PackageRequest::Check(alias),
        PackageCommand::Update(UpdateTarget::Alias(alias)) => PackageRequest::Update(Some(alias)),
        PackageCommand::Update(UpdateTarget::All) => PackageRequest::Update(None),
        PackageCommand::Load(alias) => PackageRequest::Load(alias),
        PackageCommand::Reload(alias) => PackageRequest::Reload(alias),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use halbarad_engine::TelnetEngine;
    use halbarad_package::SystemGit;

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

        let mut runtime =
            PackageRuntime::open(home.path().to_path_buf(), Arc::new(SystemGit::new())).unwrap();
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();

        assert_eq!(
            handle_packages("bogus", &mut runtime, &mut engine),
            [EngineAction::Warning(format!(
                "usage: {}",
                Command::Packages.usage()
            ))]
        );

        let actions = handle_packages(
            &format!("add-local {} as dev", package.path().display()),
            &mut runtime,
            &mut engine,
        );
        assert!(actions.is_empty());
        assert!(runtime.is_busy());
        let result = runtime.wait_operation().await;
        let actions = runtime.finish_operation(result, &mut engine);
        assert!(actions.iter().any(|action| matches!(
            action,
            EngineAction::Notice(text) if text.starts_with("Loaded: dev (")
        )));
        assert!(runtime.is_loaded("dev"));

        let actions = handle_packages("", &mut runtime, &mut engine);
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Notice(text)] if text.starts_with("dev local ") && text.contains("(loaded)")
        ));
    }
}
