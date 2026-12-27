use std::path::PathBuf;

use halbarad_engine::EngineAction;
use halbarad_package::{PackageKind, PackageManager, ResolvedPackage};
use halbarad_script::{ScriptChange, ScriptChangeOutcome};

use super::package_state::{LoadedScript, PackageLoadState, PackageRuntimeState, ScriptIdentity};
use super::script_commands::lifecycle_notice;
use super::session::SessionLifecycle;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum PackageCommand {
    List,
    Info(String),
    Add {
        source: String,
        alias: Option<String>,
    },
    AddLocal {
        path: PathBuf,
        alias: Option<String>,
    },
    Remove(String),
    Check(Option<String>),
    Update(UpdateTarget),
    Load(String),
    Reload(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum UpdateTarget {
    Alias(String),
    All,
}

pub(super) fn parse_package_command(args: &str) -> Result<PackageCommand, ()> {
    let args = args.trim();
    if args.is_empty() {
        return Ok(PackageCommand::List);
    }
    let (subcommand, rest) = match args.split_once(char::is_whitespace) {
        Some((subcommand, rest)) => (subcommand, rest.trim()),
        None => (args, ""),
    };
    match subcommand {
        "info" => single_alias(rest).map(PackageCommand::Info),
        "add" => {
            let mut parts = rest.split_whitespace();
            let source = parts.next().ok_or(())?.to_owned();
            let alias = match (parts.next(), parts.next(), parts.next()) {
                (None, _, _) => None,
                (Some("as"), Some(alias), None) => Some(alias.to_owned()),
                _ => return Err(()),
            };
            Ok(PackageCommand::Add { source, alias })
        }
        "add-local" => {
            let (path, alias) = match rest.rsplit_once(" as ") {
                Some((path, alias)) => {
                    let alias = alias.trim();
                    if path.trim().is_empty()
                        || alias.is_empty()
                        || alias.chars().any(char::is_whitespace)
                    {
                        return Err(());
                    }
                    (path.trim(), Some(alias.to_owned()))
                }
                None => {
                    if rest.is_empty() {
                        return Err(());
                    }
                    (rest, None)
                }
            };
            Ok(PackageCommand::AddLocal {
                path: PathBuf::from(path),
                alias,
            })
        }
        "remove" => single_alias(rest).map(PackageCommand::Remove),
        "load" => single_alias(rest).map(PackageCommand::Load),
        "reload" => single_alias(rest).map(PackageCommand::Reload),
        "check" => {
            if rest.is_empty() {
                Ok(PackageCommand::Check(None))
            } else {
                single_alias(rest).map(|alias| PackageCommand::Check(Some(alias)))
            }
        }
        "update" => match rest {
            "" | "--all" => Ok(PackageCommand::Update(UpdateTarget::All)),
            _ => single_alias(rest).map(|alias| PackageCommand::Update(UpdateTarget::Alias(alias))),
        },
        _ => Err(()),
    }
}

fn single_alias(rest: &str) -> Result<String, ()> {
    if rest.is_empty() || rest.chars().any(char::is_whitespace) {
        return Err(());
    }
    Ok(rest.to_owned())
}

pub(super) async fn execute(
    command: PackageCommand,
    manager: &mut Option<PackageManager>,
    session: &mut SessionLifecycle,
    loaded_packages: &mut PackageRuntimeState,
) -> Vec<EngineAction> {
    match command {
        PackageCommand::List => list(manager.as_ref(), loaded_packages),
        PackageCommand::Info(alias) => info(manager.as_ref(), loaded_packages, &alias),
        PackageCommand::Add { source, alias } => match manager.as_mut() {
            Some(manager) => {
                add_git(manager, session, loaded_packages, &source, alias.as_deref()).await
            }
            None => vec![package_storage_unavailable()],
        },
        PackageCommand::AddLocal { path, alias } => match manager.as_mut() {
            Some(manager) => add_local(manager, session, loaded_packages, &path, alias.as_deref()),
            None => vec![package_storage_unavailable()],
        },
        PackageCommand::Remove(alias) => match manager.as_mut() {
            Some(manager) => remove(manager, session, loaded_packages, &alias),
            None => vec![package_storage_unavailable()],
        },
        PackageCommand::Check(alias) => match manager.as_ref() {
            Some(manager) => check(manager, alias.as_deref()).await,
            None => vec![package_storage_unavailable()],
        },
        PackageCommand::Update(target) => match manager.as_mut() {
            Some(manager) => update(manager, session, loaded_packages, target).await,
            None => vec![package_storage_unavailable()],
        },
        PackageCommand::Load(alias) => match manager.as_ref() {
            Some(manager) => load(manager, session, loaded_packages, &alias),
            None => vec![package_storage_unavailable()],
        },
        PackageCommand::Reload(alias) => match manager.as_ref() {
            Some(manager) => reload(manager, session, loaded_packages, &alias),
            None => vec![package_storage_unavailable()],
        },
    }
}

fn package_storage_unavailable() -> EngineAction {
    EngineAction::Error("package storage is not configured".to_owned())
}

fn package_loaded_scripts(package: &ResolvedPackage) -> Vec<LoadedScript> {
    package
        .scripts
        .iter()
        .map(|script| LoadedScript {
            name: script.name.clone(),
            path: script.path.clone(),
        })
        .collect()
}

fn first_loaded_conflict(
    session: &SessionLifecycle,
    package: &ResolvedPackage,
    allowed: &[PathBuf],
) -> Option<PathBuf> {
    let loaded = session.engine().loaded_script_paths_in_order();
    package
        .scripts
        .iter()
        .map(|script| script.path.clone())
        .find(|path| !allowed.contains(path) && loaded.contains(path))
}

fn conflict_reason(path: &std::path::Path, runtime: &PackageRuntimeState) -> String {
    format!(
        "script already loaded: {}",
        ScriptIdentity::for_loaded_path(path, runtime)
    )
}

fn conflict_message(alias: &str, path: &std::path::Path, runtime: &PackageRuntimeState) -> String {
    format!(
        "cannot load package {alias}: {}; run /reset first",
        conflict_reason(path, runtime)
    )
}

fn build_script_changes(old: &[LoadedScript], package: &ResolvedPackage) -> Vec<ScriptChange> {
    let mut changes = Vec::new();
    for script in &package.scripts {
        if let Some(old_script) = old.iter().find(|old| old.name == script.name) {
            changes.push(ScriptChange {
                old_path: Some(old_script.path.clone()),
                new_path: Some(script.path.clone()),
            });
        } else {
            changes.push(ScriptChange {
                old_path: None,
                new_path: Some(script.path.clone()),
            });
        }
    }
    for old_script in old {
        if !package
            .scripts
            .iter()
            .any(|script| script.name == old_script.name)
        {
            changes.push(ScriptChange {
                old_path: Some(old_script.path.clone()),
                new_path: None,
            });
        }
    }
    changes
}

fn extend_outcome_actions(
    alias: &str,
    verb: &str,
    outcome: ScriptChangeOutcome,
    actions: &mut Vec<EngineAction>,
) {
    for applied in outcome.scripts {
        actions.extend(applied.outcome.actions);
        let identity = ScriptIdentity::package(alias, &applied.path);
        actions.push(lifecycle_notice(
            verb,
            &identity.to_string(),
            applied.outcome.banner.as_deref(),
        ));
        actions.extend(applied.outcome.callback_actions);
    }
    actions.extend(outcome.trailing_actions);
}

fn list(
    manager: Option<&PackageManager>,
    loaded_packages: &PackageRuntimeState,
) -> Vec<EngineAction> {
    let Some(manager) = manager else {
        return vec![EngineAction::Notice("no packages installed".to_owned())];
    };
    let aliases = manager.aliases();
    if aliases.is_empty() {
        return vec![EngineAction::Notice("no packages installed".to_owned())];
    }
    aliases
        .into_iter()
        .map(|alias| match manager.resolve(&alias) {
            Ok(package) => list_line(&package, loaded_packages.state(&alias)),
            Err(error) => EngineAction::Error(format!("package `{alias}`: {error}")),
        })
        .collect()
}

fn list_line(package: &ResolvedPackage, state: PackageLoadState<'_>) -> EngineAction {
    let suffix = match state {
        PackageLoadState::Loaded(_) => " (loaded)",
        PackageLoadState::Failed(_) => " (load failed)",
        PackageLoadState::NotLoaded => "",
    };
    match &package.kind {
        PackageKind::Git { source, commit } => EngineAction::Notice(format!(
            "{} installed {} {}{}",
            package.alias,
            short_commit(commit),
            source,
            suffix
        )),
        PackageKind::Local { path } => EngineAction::Notice(format!(
            "{} local {}{}",
            package.alias,
            path.display(),
            suffix
        )),
    }
}

fn info(
    manager: Option<&PackageManager>,
    loaded_packages: &PackageRuntimeState,
    alias: &str,
) -> Vec<EngineAction> {
    let Some(manager) = manager else {
        return vec![package_storage_unavailable()];
    };
    let package = match manager.resolve(alias) {
        Ok(package) => package,
        Err(error) => return vec![EngineAction::Error(format!("info failed: {error}"))],
    };
    let mut lines = vec![format!("alias: {}", package.alias)];
    match &package.kind {
        PackageKind::Git { source, commit } => {
            lines.push(format!("source: {source}"));
            lines.push(format!("commit: {commit}"));
        }
        PackageKind::Local { path } => {
            lines.push(format!("local: {}", path.display()));
        }
    }
    lines.push(format!("scripts: {}", package.manifest.scripts.join(", ")));
    let state = match loaded_packages.state(alias) {
        PackageLoadState::NotLoaded => "not loaded".to_owned(),
        PackageLoadState::Loaded(_) => "loaded".to_owned(),
        PackageLoadState::Failed(reason) => format!("load failed: {reason}"),
    };
    lines.push(format!("state: {state}"));
    vec![EngineAction::Notice(lines.join("\n"))]
}

async fn add_git(
    manager: &mut PackageManager,
    session: &mut SessionLifecycle,
    loaded_packages: &mut PackageRuntimeState,
    source: &str,
    alias: Option<&str>,
) -> Vec<EngineAction> {
    match manager.add_git(source, alias).await {
        Ok(package) => finish_add(manager, session, loaded_packages, package),
        Err(error) => vec![EngineAction::Error(format!("add failed: {error}"))],
    }
}

fn add_local(
    manager: &mut PackageManager,
    session: &mut SessionLifecycle,
    loaded_packages: &mut PackageRuntimeState,
    path: &std::path::Path,
    alias: Option<&str>,
) -> Vec<EngineAction> {
    match manager.add_local(path, alias) {
        Ok(package) => finish_add(manager, session, loaded_packages, package),
        Err(error) => vec![EngineAction::Error(format!("add-local failed: {error}"))],
    }
}

fn finish_add(
    manager: &mut PackageManager,
    session: &mut SessionLifecycle,
    loaded_packages: &mut PackageRuntimeState,
    package: ResolvedPackage,
) -> Vec<EngineAction> {
    let alias = package.alias.clone();
    if let Some(conflict) = first_loaded_conflict(session, &package, &[]) {
        let mut actions = vec![EngineAction::Error(format!(
            "load failed for {alias}: {}",
            conflict_message(&alias, &conflict, loaded_packages)
        ))];
        if let Err(rollback_error) = manager.remove(&alias) {
            actions.push(EngineAction::Error(format!(
                "rollback failed for {alias}: {rollback_error}"
            )));
        }
        loaded_packages.clear(&alias);
        return actions;
    }
    let changes = package
        .scripts
        .iter()
        .map(|script| ScriptChange {
            old_path: None,
            new_path: Some(script.path.clone()),
        })
        .collect::<Vec<_>>();
    match session.engine_mut().apply_script_changes(&changes, false) {
        Ok(outcome) => {
            loaded_packages.mark_loaded(alias.clone(), package_loaded_scripts(&package));
            let mut actions = Vec::new();
            extend_outcome_actions(&alias, "Loaded", outcome, &mut actions);
            actions
        }
        Err(error) => {
            let mut actions = vec![EngineAction::Error(format!(
                "load failed for {alias}: {error}"
            ))];
            if let Err(rollback_error) = manager.remove(&alias) {
                actions.push(EngineAction::Error(format!(
                    "rollback failed for {alias}: {rollback_error}"
                )));
            }
            loaded_packages.clear(&alias);
            actions
        }
    }
}

fn remove(
    manager: &mut PackageManager,
    session: &SessionLifecycle,
    loaded_packages: &mut PackageRuntimeState,
    alias: &str,
) -> Vec<EngineAction> {
    if !session.engine().scripts().is_empty() {
        return vec![EngineAction::Warning(format!(
            "scripts loaded; run /reset before removing {alias}"
        ))];
    }
    match manager.remove(alias) {
        Ok(()) => {
            loaded_packages.clear(alias);
            vec![EngineAction::Notice(format!("Removed: {alias}"))]
        }
        Err(error) => vec![EngineAction::Error(format!("remove failed: {error}"))],
    }
}

fn load(
    manager: &PackageManager,
    session: &mut SessionLifecycle,
    loaded_packages: &mut PackageRuntimeState,
    alias: &str,
) -> Vec<EngineAction> {
    let package = match manager.resolve(alias) {
        Ok(package) => package,
        Err(error) => {
            let reason = error.to_string();
            loaded_packages.mark_failed(alias.to_owned(), reason.clone());
            return vec![EngineAction::Error(format!("load failed: {reason}"))];
        }
    };
    if loaded_packages.is_loaded(alias) {
        return vec![EngineAction::Warning(format!(
            "package already loaded: {alias}"
        ))];
    }
    if let Some(conflict) = first_loaded_conflict(session, &package, &[]) {
        let reason = conflict_reason(&conflict, loaded_packages);
        loaded_packages.mark_failed(alias.to_owned(), reason.clone());
        return vec![EngineAction::Error(format!(
            "load failed: cannot load package {alias}: {reason}; run /reset first"
        ))];
    }
    let changes = package
        .scripts
        .iter()
        .map(|script| ScriptChange {
            old_path: None,
            new_path: Some(script.path.clone()),
        })
        .collect::<Vec<_>>();
    match session.engine_mut().apply_script_changes(&changes, false) {
        Ok(outcome) => {
            loaded_packages.mark_loaded(alias.to_owned(), package_loaded_scripts(&package));
            let mut actions = Vec::new();
            extend_outcome_actions(alias, "Loaded", outcome, &mut actions);
            actions
        }
        Err(error) => {
            loaded_packages.mark_failed(alias.to_owned(), error.clone());
            vec![EngineAction::Error(format!("load failed: {error}"))]
        }
    }
}

fn reload(
    manager: &PackageManager,
    session: &mut SessionLifecycle,
    loaded_packages: &mut PackageRuntimeState,
    alias: &str,
) -> Vec<EngineAction> {
    let package = match manager.resolve(alias) {
        Ok(package) => package,
        Err(error) => return vec![EngineAction::Error(format!("reload failed: {error}"))],
    };
    let Some(old_scripts) = loaded_packages.loaded(alias).map(<[LoadedScript]>::to_vec) else {
        return vec![EngineAction::Warning(format!(
            "package not loaded: {alias}; run /packages load {alias}"
        ))];
    };
    let old_paths = old_scripts
        .iter()
        .map(|script| script.path.clone())
        .collect::<Vec<_>>();
    if let Some(conflict) = first_loaded_conflict(session, &package, &old_paths) {
        return vec![EngineAction::Error(format!(
            "reload failed: {}",
            conflict_message(alias, &conflict, loaded_packages)
        ))];
    }
    let changes = build_script_changes(&old_scripts, &package);
    match session.engine_mut().apply_script_changes(&changes, false) {
        Ok(outcome) => {
            loaded_packages.mark_loaded(alias.to_owned(), package_loaded_scripts(&package));
            let mut actions = Vec::new();
            extend_outcome_actions(alias, "Reloaded", outcome, &mut actions);
            actions
        }
        Err(error) => vec![EngineAction::Error(format!("reload failed: {error}"))],
    }
}

async fn check(manager: &PackageManager, alias: Option<&str>) -> Vec<EngineAction> {
    let targets = match alias {
        Some(alias) => {
            if !manager.has_alias(alias) {
                return vec![EngineAction::Error(format!("package not found: {alias}"))];
            }
            vec![alias.to_owned()]
        }
        None => manager
            .aliases()
            .into_iter()
            .filter(|alias| !manager.is_local(alias))
            .collect(),
    };
    if targets.is_empty() {
        return vec![EngineAction::Notice("no packages to check".to_owned())];
    }
    let mut actions = Vec::new();
    for alias in targets {
        if manager.is_local(&alias) {
            actions.push(EngineAction::Warning(format!(
                "local packages do not have remote update checks: {alias}"
            )));
            continue;
        }
        match manager.check_update(&alias).await {
            Ok(result) if result.update_available => {
                actions.push(EngineAction::Notice(format!(
                    "Update available: {} ({} -> {})",
                    result.alias,
                    short_commit(&result.current),
                    short_commit(&result.latest)
                )));
            }
            Ok(result) => actions.push(EngineAction::Notice(format!(
                "Up to date: {} ({})",
                result.alias,
                short_commit(&result.latest)
            ))),
            Err(error) => actions.push(EngineAction::Error(format!(
                "check failed for {alias}: {error}"
            ))),
        }
    }
    actions
}

async fn update(
    manager: &mut PackageManager,
    session: &mut SessionLifecycle,
    loaded_packages: &mut PackageRuntimeState,
    target: UpdateTarget,
) -> Vec<EngineAction> {
    let targets = match target {
        UpdateTarget::Alias(alias) => {
            if !manager.has_alias(&alias) {
                return vec![EngineAction::Error(format!("package not found: {alias}"))];
            }
            vec![alias]
        }
        UpdateTarget::All => manager
            .aliases()
            .into_iter()
            .filter(|alias| !manager.is_local(alias))
            .collect(),
    };
    if targets.is_empty() {
        return vec![EngineAction::Notice("no packages to update".to_owned())];
    }
    let mut actions = Vec::new();
    for alias in targets {
        if manager.is_local(&alias) {
            actions.push(EngineAction::Warning(format!(
                "local packages do not update from a remote: {alias}"
            )));
            continue;
        }
        let old_scripts = loaded_packages.loaded(&alias).map(<[LoadedScript]>::to_vec);
        let update_outcome = match manager.update(&alias).await {
            Ok(outcome) => outcome,
            Err(error) => {
                actions.push(EngineAction::Error(format!(
                    "update failed for {alias}: {error}"
                )));
                continue;
            }
        };
        let transition = format!(
            "{} ({} -> {})",
            alias,
            short_commit(&update_outcome.old_commit),
            short_commit(&update_outcome.new_commit)
        );
        if !update_outcome.changed {
            actions.push(EngineAction::Notice(format!(
                "Up to date: {alias} ({})",
                short_commit(&update_outcome.new_commit)
            )));
            continue;
        }
        let Some(old_scripts) = old_scripts else {
            actions.push(EngineAction::Notice(format!("Updated: {transition}")));
            continue;
        };
        let old_paths = old_scripts
            .iter()
            .map(|script| script.path.clone())
            .collect::<Vec<_>>();
        if let Some(conflict) = first_loaded_conflict(session, &update_outcome.package, &old_paths)
        {
            let mut message = format!(
                "update failed for {alias}: {}",
                conflict_message(&alias, &conflict, loaded_packages)
            );
            if let Err(rollback_error) =
                manager.rollback_git_update(&alias, &update_outcome.old_commit)
            {
                message.push_str(&format!("; rollback failed: {rollback_error}"));
            }
            actions.push(EngineAction::Error(message));
            continue;
        }
        let changes = build_script_changes(&old_scripts, &update_outcome.package);
        match session.engine_mut().apply_script_changes(&changes, false) {
            Ok(applied) => {
                loaded_packages.mark_loaded(
                    alias.clone(),
                    package_loaded_scripts(&update_outcome.package),
                );
                extend_outcome_actions(&alias, "Updated", applied, &mut actions);
                actions.push(EngineAction::Notice(format!("Commit: {transition}")));
            }
            Err(error) => {
                let mut message = format!("update failed for {alias}: {error}");
                if let Err(rollback_error) =
                    manager.rollback_git_update(&alias, &update_outcome.old_commit)
                {
                    message.push_str(&format!("; rollback failed: {rollback_error}"));
                }
                actions.push(EngineAction::Error(message));
            }
        }
    }
    actions
}

fn short_commit(commit: &str) -> &str {
    &commit[..commit.len().min(7)]
}

#[cfg(test)]
mod tests {
    use std::future::Future;
    use std::path::{Path, PathBuf};
    use std::pin::Pin;
    use std::sync::{Arc, Mutex};

    use halbarad_engine::{Engine, EngineEvent, TelnetEngine};
    use halbarad_package::{GitBackend, SystemGit};
    use halbarad_protocol::{ProtocolEvent, ServerLine};
    use halbarad_script::ScriptedEngine;
    use halbarad_slash_commands::{Command, CommandOwner};

    use super::*;
    use crate::script_commands;
    use crate::session::SessionLifecycle;

    fn session() -> SessionLifecycle {
        SessionLifecycle::new(ScriptedEngine::new(TelnetEngine::new()).unwrap(), None)
    }

    const COMMIT_A: &str = "0123456789abcdef0123456789abcdef01234567";
    const COMMIT_B: &str = "fedcba9876543210fedcba9876543210fedcba98";
    const COMMIT_C: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    struct FakeGit {
        commit: Mutex<String>,
        main: Mutex<String>,
    }

    impl FakeGit {
        fn new(commit: &str, main: &str) -> Self {
            Self {
                commit: Mutex::new(commit.to_owned()),
                main: Mutex::new(main.to_owned()),
            }
        }

        fn set(&self, commit: &str, main: &str) {
            *self.commit.lock().unwrap() = commit.to_owned();
            *self.main.lock().unwrap() = main.to_owned();
        }
    }

    impl GitBackend for FakeGit {
        fn check_version<'a>(
            &'a self,
        ) -> Pin<Box<dyn Future<Output = halbarad_package::Result<()>> + Send + 'a>> {
            Box::pin(async { Ok(()) })
        }

        fn ls_remote_default_commit<'a>(
            &'a self,
            _source: &'a str,
        ) -> Pin<Box<dyn Future<Output = halbarad_package::Result<String>> + Send + 'a>> {
            Box::pin(async move { Ok(self.commit.lock().unwrap().clone()) })
        }

        fn fetch_commit<'a>(
            &'a self,
            _source: &'a str,
            _mirror: &'a Path,
            _commit: &'a str,
        ) -> Pin<Box<dyn Future<Output = halbarad_package::Result<()>> + Send + 'a>> {
            Box::pin(async { Ok(()) })
        }

        fn checkout_commit<'a>(
            &'a self,
            _mirror: &'a Path,
            _commit: &'a str,
            destination: &'a Path,
        ) -> Pin<Box<dyn Future<Output = halbarad_package::Result<()>> + Send + 'a>> {
            Box::pin(async move {
                let main = self.main.lock().unwrap().clone();
                std::fs::create_dir_all(destination)?;
                std::fs::write(
                    destination.join("halbarad-package.toml"),
                    "schema = 1\nentry = \"main.luau\"\n",
                )?;
                std::fs::write(destination.join("main.luau"), main)?;
                Ok(())
            })
        }
    }

    fn local_package(script: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("halbarad-package.toml"),
            "schema = 1\nentry = \"main.luau\"\n",
        )
        .unwrap();
        std::fs::write(dir.path().join("main.luau"), script).unwrap();
        dir
    }

    fn local_multi_package(scripts: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let names = scripts
            .iter()
            .map(|(name, _)| format!("\"{name}\""))
            .collect::<Vec<_>>()
            .join(", ");
        std::fs::write(
            dir.path().join("halbarad-package.toml"),
            format!("schema = 2\nscripts = [{names}]\n"),
        )
        .unwrap();
        for (name, source) in scripts {
            std::fs::write(dir.path().join(name), source).unwrap();
        }
        dir
    }

    #[test]
    fn parses_package_command_forms() {
        assert_eq!(parse_package_command(""), Ok(PackageCommand::List));
        assert_eq!(
            parse_package_command("info acme/mume"),
            Ok(PackageCommand::Info("acme/mume".to_owned()))
        );
        assert_eq!(
            parse_package_command("add https://example.test/a/b as tools"),
            Ok(PackageCommand::Add {
                source: "https://example.test/a/b".to_owned(),
                alias: Some("tools".to_owned())
            })
        );
        assert_eq!(
            parse_package_command("add-local /a b/c as tools"),
            Ok(PackageCommand::AddLocal {
                path: PathBuf::from("/a b/c"),
                alias: Some("tools".to_owned())
            })
        );
        assert_eq!(
            parse_package_command("update --all"),
            Ok(PackageCommand::Update(UpdateTarget::All))
        );
        assert_eq!(
            parse_package_command("update tools"),
            Ok(PackageCommand::Update(UpdateTarget::Alias(
                "tools".to_owned()
            )))
        );
        assert_eq!(
            parse_package_command("check"),
            Ok(PackageCommand::Check(None))
        );
        assert!(parse_package_command("bogus").is_err());
        assert!(parse_package_command("add").is_err());
        assert!(parse_package_command("remove a b").is_err());
    }

    #[tokio::test]
    async fn local_package_commands_list_info_load_reload_and_remove() {
        let home = tempfile::tempdir().unwrap();
        let package = local_package(r#"trigger_literal("hello", function() print("old") end)"#);
        let mut manager = Some(
            PackageManager::open(home.path().to_path_buf(), Arc::new(SystemGit::new())).unwrap(),
        );
        let mut session = session();
        let mut loaded = PackageRuntimeState::default();

        let actions = execute(
            PackageCommand::List,
            &mut manager,
            &mut session,
            &mut loaded,
        )
        .await;
        assert_eq!(
            actions,
            [EngineAction::Notice("no packages installed".to_owned())]
        );

        let actions = execute(
            PackageCommand::AddLocal {
                path: package.path().to_path_buf(),
                alias: Some("dev".to_owned()),
            },
            &mut manager,
            &mut session,
            &mut loaded,
        )
        .await;
        assert!(actions.iter().any(|action| matches!(
            action,
            EngineAction::Notice(text) if text.starts_with("Loaded: dev (")
        )));
        assert!(loaded.is_loaded("dev"));
        assert_eq!(session.engine().scripts().len(), 1);

        let actions = execute(
            PackageCommand::List,
            &mut manager,
            &mut session,
            &mut loaded,
        )
        .await;
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Notice(text)] if text.starts_with("dev local ") && text.contains("(loaded)")
        ));

        let actions = execute(
            PackageCommand::Info("dev".to_owned()),
            &mut manager,
            &mut session,
            &mut loaded,
        )
        .await;
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Notice(text)]
                if text.contains("alias: dev")
                    && text.contains("local: ")
                    && text.contains("scripts: main.luau")
                    && text.contains("state: loaded")
        ));

        let (command, args) = Command::parse_for(CommandOwner::App, "/scripts").unwrap();
        assert_eq!(command, Command::Scripts);
        let actions = script_commands::handle(&mut session, command, args, &loaded);
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Notice(text)] if text.starts_with("dev (")
        ));

        let entry = loaded.loaded("dev").unwrap()[0].path.clone();
        let line = format!("/scripts reload {}", entry.display());
        let (command, args) = Command::parse_for(CommandOwner::App, &line).unwrap();
        let actions = script_commands::handle(&mut session, command, args, &loaded);
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Warning(text)] if text.contains("/packages reload dev")
        ));

        std::fs::write(
            package.path().join("main.luau"),
            r#"trigger_literal("hello", function() print("new") end)"#,
        )
        .unwrap();
        let actions = execute(
            PackageCommand::Reload("dev".to_owned()),
            &mut manager,
            &mut session,
            &mut loaded,
        )
        .await;
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Notice(text)] if text.starts_with("Reloaded: dev (")
        ));

        let actions =
            session
                .engine_mut()
                .apply(EngineEvent::Connection(ProtocolEvent::ServerLine(
                    ServerLine {
                        text: "hello".to_owned(),
                        generation: 1,
                    },
                )));
        assert!(actions.contains(&EngineAction::ScriptOutput("new".to_owned())));

        let actions = execute(
            PackageCommand::Remove("dev".to_owned()),
            &mut manager,
            &mut session,
            &mut loaded,
        )
        .await;
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Warning(text)] if text.contains("/reset")
        ));

        let _ = script_commands::reset_scripts(&mut session);
        loaded.clear_all();
        let actions = execute(
            PackageCommand::Remove("dev".to_owned()),
            &mut manager,
            &mut session,
            &mut loaded,
        )
        .await;
        assert_eq!(actions, [EngineAction::Notice("Removed: dev".to_owned())]);
        assert!(manager.as_ref().unwrap().aliases().is_empty());
    }

    #[tokio::test]
    async fn load_refuses_when_manifest_script_is_already_loaded_raw() {
        let home = tempfile::tempdir().unwrap();
        let package = local_package("marker = 1");
        let mut manager = Some(
            PackageManager::open(home.path().to_path_buf(), Arc::new(SystemGit::new())).unwrap(),
        );
        let resolved = manager
            .as_mut()
            .unwrap()
            .add_local(package.path(), Some("dev"))
            .unwrap();
        let mut session = session();
        session
            .engine_mut()
            .load_script_strict(&resolved.scripts[0].path)
            .unwrap();
        let mut loaded = PackageRuntimeState::default();

        let actions = execute(
            PackageCommand::List,
            &mut manager,
            &mut session,
            &mut loaded,
        )
        .await;
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Notice(text)] if text.starts_with("dev local ") && !text.contains("(loaded)")
        ));

        let actions = execute(
            PackageCommand::Load("dev".to_owned()),
            &mut manager,
            &mut session,
            &mut loaded,
        )
        .await;
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Error(text)]
                if text.contains("script already loaded") && text.contains("/reset")
        ));
        assert!(!loaded.is_loaded("dev"));
        assert!(matches!(
            loaded.state("dev"),
            PackageLoadState::Failed(reason) if reason.contains("script already loaded")
        ));
        assert!(manager.as_ref().unwrap().has_alias("dev"));

        let actions = execute(
            PackageCommand::List,
            &mut manager,
            &mut session,
            &mut loaded,
        )
        .await;
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Notice(text)] if text.contains("(load failed)")
        ));
        let actions = execute(
            PackageCommand::Info("dev".to_owned()),
            &mut manager,
            &mut session,
            &mut loaded,
        )
        .await;
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Notice(text)]
                if text.contains("state: load failed: script already loaded:")
        ));

        let actions = execute(
            PackageCommand::Remove("dev".to_owned()),
            &mut manager,
            &mut session,
            &mut loaded,
        )
        .await;
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Warning(text)] if text.contains("/reset")
        ));
    }

    #[tokio::test]
    async fn add_local_rolls_back_registration_when_script_fails_to_load() {
        let home = tempfile::tempdir().unwrap();
        let package = local_package("function (");
        let mut manager = Some(
            PackageManager::open(home.path().to_path_buf(), Arc::new(SystemGit::new())).unwrap(),
        );
        let mut session = session();
        let mut loaded = PackageRuntimeState::default();
        let actions = execute(
            PackageCommand::AddLocal {
                path: package.path().to_path_buf(),
                alias: Some("broken".to_owned()),
            },
            &mut manager,
            &mut session,
            &mut loaded,
        )
        .await;
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Error(text)] if text.contains("load failed for broken")
        ));
        assert!(manager.as_ref().unwrap().aliases().is_empty());
        assert!(!loaded.is_loaded("broken"));
        assert!(session.engine().scripts().is_empty());
    }

    #[tokio::test]
    async fn update_replaces_loaded_script_and_rolls_back_on_load_failure() {
        let home = tempfile::tempdir().unwrap();
        let git = Arc::new(FakeGit::new(
            COMMIT_A,
            r#"trigger_literal("hello", function() print("old") end)"#,
        ));
        let mut manager =
            Some(PackageManager::open(home.path().to_path_buf(), git.clone()).unwrap());
        let mut session = session();
        let mut loaded = PackageRuntimeState::default();

        let actions = execute(
            PackageCommand::Add {
                source: "https://example.test/acme/tools".to_owned(),
                alias: Some("tools".to_owned()),
            },
            &mut manager,
            &mut session,
            &mut loaded,
        )
        .await;
        assert!(actions.iter().any(|action| matches!(
            action,
            EngineAction::Notice(text) if text.starts_with("Loaded: tools (")
        )));
        let old_entry = loaded.loaded("tools").unwrap()[0].path.clone();

        git.set(COMMIT_B, "function (");
        let actions = execute(
            PackageCommand::Update(UpdateTarget::Alias("tools".to_owned())),
            &mut manager,
            &mut session,
            &mut loaded,
        )
        .await;
        assert!(actions.iter().any(|action| matches!(
            action,
            EngineAction::Error(text) if text.contains("update failed for tools")
        )));
        assert_eq!(loaded.loaded("tools").unwrap()[0].path, old_entry);
        assert_eq!(
            manager.as_ref().unwrap().resolve("tools").unwrap().kind,
            PackageKind::Git {
                source: "https://example.test/acme/tools".to_owned(),
                commit: COMMIT_A.to_owned()
            }
        );
        let actions =
            session
                .engine_mut()
                .apply(EngineEvent::Connection(ProtocolEvent::ServerLine(
                    ServerLine {
                        text: "hello".to_owned(),
                        generation: 1,
                    },
                )));
        assert!(actions.contains(&EngineAction::ScriptOutput("old".to_owned())));

        git.set(
            COMMIT_C,
            r#"trigger_literal("hello", function() print("new") end)"#,
        );
        let actions = execute(
            PackageCommand::Update(UpdateTarget::Alias("tools".to_owned())),
            &mut manager,
            &mut session,
            &mut loaded,
        )
        .await;
        assert!(actions.iter().any(|action| matches!(
            action,
            EngineAction::Notice(text) if text.starts_with("Updated: tools (")
        )));
        assert_ne!(loaded.loaded("tools").unwrap()[0].path, old_entry);
        assert_eq!(
            manager.as_ref().unwrap().resolve("tools").unwrap().kind,
            PackageKind::Git {
                source: "https://example.test/acme/tools".to_owned(),
                commit: COMMIT_C.to_owned()
            }
        );
        let actions =
            session
                .engine_mut()
                .apply(EngineEvent::Connection(ProtocolEvent::ServerLine(
                    ServerLine {
                        text: "hello".to_owned(),
                        generation: 1,
                    },
                )));
        assert!(actions.contains(&EngineAction::ScriptOutput("new".to_owned())));
    }

    #[tokio::test]
    async fn update_and_check_local_packages_report_no_remote() {
        let home = tempfile::tempdir().unwrap();
        let package = local_package("x = 1");
        let mut manager = Some(
            PackageManager::open(home.path().to_path_buf(), Arc::new(SystemGit::new())).unwrap(),
        );
        let mut session = session();
        let mut loaded = PackageRuntimeState::default();
        execute(
            PackageCommand::AddLocal {
                path: package.path().to_path_buf(),
                alias: Some("dev".to_owned()),
            },
            &mut manager,
            &mut session,
            &mut loaded,
        )
        .await;
        let actions = execute(
            PackageCommand::Check(Some("dev".to_owned())),
            &mut manager,
            &mut session,
            &mut loaded,
        )
        .await;
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Warning(text)] if text.contains("local packages do not have remote")
        ));
        let actions = execute(
            PackageCommand::Update(UpdateTarget::Alias("dev".to_owned())),
            &mut manager,
            &mut session,
            &mut loaded,
        )
        .await;
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Warning(text)] if text.contains("local packages do not update")
        ));
        assert!(session.engine().scripts().len() == 1);
    }

    #[tokio::test]
    async fn multi_script_local_package_loads_reloads_and_updates_script_set() {
        let home = tempfile::tempdir().unwrap();
        let package = local_multi_package(&[
            (
                "main.luau",
                r#"trigger_literal("hello", function() print("old-main") end)"#,
            ),
            (
                "extra.luau",
                r#"trigger_literal("world", function() print("old-extra") end)"#,
            ),
        ]);
        let mut manager = Some(
            PackageManager::open(home.path().to_path_buf(), Arc::new(SystemGit::new())).unwrap(),
        );
        let mut session = session();
        let mut loaded = PackageRuntimeState::default();

        let actions = execute(
            PackageCommand::AddLocal {
                path: package.path().to_path_buf(),
                alias: Some("bundle".to_owned()),
            },
            &mut manager,
            &mut session,
            &mut loaded,
        )
        .await;
        assert!(actions.iter().any(|action| matches!(
            action,
            EngineAction::Notice(text) if text.starts_with("Loaded: bundle (")
        )));
        assert_eq!(session.engine().scripts().len(), 2);
        let root = package.path().canonicalize().unwrap();
        assert_eq!(
            session.engine().loaded_script_paths_in_order(),
            [root.join("main.luau"), root.join("extra.luau"),]
        );
        assert_eq!(
            loaded
                .loaded("bundle")
                .unwrap()
                .iter()
                .map(|script| script.name.as_str())
                .collect::<Vec<_>>(),
            ["main.luau", "extra.luau"]
        );

        let (command, args) = Command::parse_for(CommandOwner::App, "/scripts").unwrap();
        let actions = script_commands::handle(&mut session, command, args, &loaded);
        let texts = actions
            .iter()
            .filter_map(|action| match action {
                EngineAction::Notice(text) => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert!(
            texts
                .iter()
                .any(|text| text.starts_with("bundle (") && text.contains("main.luau"))
        );
        assert!(
            texts
                .iter()
                .any(|text| text.starts_with("bundle (") && text.contains("extra.luau"))
        );

        let actions = execute(
            PackageCommand::Info("bundle".to_owned()),
            &mut manager,
            &mut session,
            &mut loaded,
        )
        .await;
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Notice(text)]
                if text.contains("scripts: main.luau, extra.luau")
                    && text.contains("state: loaded")
        ));

        std::fs::write(
            package.path().join("main.luau"),
            r#"trigger_literal("hello", function() print("new-main") end)"#,
        )
        .unwrap();
        std::fs::write(
            package.path().join("extra.luau"),
            r#"trigger_literal("world", function() print("new-extra") end)"#,
        )
        .unwrap();
        let actions = execute(
            PackageCommand::Reload("bundle".to_owned()),
            &mut manager,
            &mut session,
            &mut loaded,
        )
        .await;
        assert!(
            actions
                .iter()
                .filter(|action| matches!(
                    action,
                    EngineAction::Notice(text) if text.starts_with("Reloaded: bundle (")
                ))
                .count()
                == 2
        );
        let hello = session
            .engine_mut()
            .apply(EngineEvent::Connection(ProtocolEvent::ServerLine(
                ServerLine {
                    text: "hello".to_owned(),
                    generation: 1,
                },
            )));
        assert!(hello.contains(&EngineAction::ScriptOutput("new-main".to_owned())));
        let world = session
            .engine_mut()
            .apply(EngineEvent::Connection(ProtocolEvent::ServerLine(
                ServerLine {
                    text: "world".to_owned(),
                    generation: 1,
                },
            )));
        assert!(world.contains(&EngineAction::ScriptOutput("new-extra".to_owned())));

        std::fs::write(
            package.path().join("main.luau"),
            r#"trigger_literal("hello", function() print("failed-main") end)"#,
        )
        .unwrap();
        std::fs::write(package.path().join("extra.luau"), "function (").unwrap();
        let actions = execute(
            PackageCommand::Reload("bundle".to_owned()),
            &mut manager,
            &mut session,
            &mut loaded,
        )
        .await;
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Error(text)] if text.contains("reload failed")
        ));
        let hello = session
            .engine_mut()
            .apply(EngineEvent::Connection(ProtocolEvent::ServerLine(
                ServerLine {
                    text: "hello".to_owned(),
                    generation: 1,
                },
            )));
        assert!(hello.contains(&EngineAction::ScriptOutput("new-main".to_owned())));
        let world = session
            .engine_mut()
            .apply(EngineEvent::Connection(ProtocolEvent::ServerLine(
                ServerLine {
                    text: "world".to_owned(),
                    generation: 1,
                },
            )));
        assert!(world.contains(&EngineAction::ScriptOutput("new-extra".to_owned())));

        std::fs::write(
            package.path().join("halbarad-package.toml"),
            "schema = 2\nscripts = [\"main.luau\", \"third.luau\"]\n",
        )
        .unwrap();
        std::fs::write(
            package.path().join("main.luau"),
            r#"trigger_literal("hello", function() print("final-main") end)"#,
        )
        .unwrap();
        std::fs::write(
            package.path().join("third.luau"),
            r#"trigger_literal("third", function() print("new-third") end)"#,
        )
        .unwrap();
        let actions = execute(
            PackageCommand::Reload("bundle".to_owned()),
            &mut manager,
            &mut session,
            &mut loaded,
        )
        .await;
        assert!(
            actions
                .iter()
                .filter(|action| matches!(
                    action,
                    EngineAction::Notice(text) if text.starts_with("Reloaded: bundle (")
                ))
                .count()
                == 2
        );
        assert_eq!(
            loaded
                .loaded("bundle")
                .unwrap()
                .iter()
                .map(|script| script.name.as_str())
                .collect::<Vec<_>>(),
            ["main.luau", "third.luau"]
        );
        assert_eq!(
            session.engine().loaded_script_paths_in_order(),
            [root.join("main.luau"), root.join("third.luau"),]
        );
    }

    #[tokio::test]
    async fn multi_script_package_load_failure_rolls_back_earlier_scripts() {
        let home = tempfile::tempdir().unwrap();
        let package = local_multi_package(&[
            ("main.luau", "loaded_marker = true"),
            ("broken.luau", "function ("),
        ]);
        let mut manager = Some(
            PackageManager::open(home.path().to_path_buf(), Arc::new(SystemGit::new())).unwrap(),
        );
        let mut session = session();
        let mut loaded = PackageRuntimeState::default();

        let actions = execute(
            PackageCommand::AddLocal {
                path: package.path().to_path_buf(),
                alias: Some("broken".to_owned()),
            },
            &mut manager,
            &mut session,
            &mut loaded,
        )
        .await;
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Error(text)] if text.contains("load failed for broken")
        ));
        assert!(manager.as_ref().unwrap().aliases().is_empty());
        assert!(!loaded.is_loaded("broken"));
        assert!(session.engine().scripts().is_empty());
    }

    #[tokio::test]
    async fn add_local_conflict_names_existing_package_identity() {
        let home = tempfile::tempdir().unwrap();
        let package = local_multi_package(&[("main.luau", "x = 1")]);
        let mut manager = Some(
            PackageManager::open(home.path().to_path_buf(), Arc::new(SystemGit::new())).unwrap(),
        );
        let mut session = session();
        let mut loaded = PackageRuntimeState::default();
        execute(
            PackageCommand::AddLocal {
                path: package.path().to_path_buf(),
                alias: Some("first".to_owned()),
            },
            &mut manager,
            &mut session,
            &mut loaded,
        )
        .await;

        let actions = execute(
            PackageCommand::AddLocal {
                path: package.path().to_path_buf(),
                alias: Some("second".to_owned()),
            },
            &mut manager,
            &mut session,
            &mut loaded,
        )
        .await;
        let main = package.path().canonicalize().unwrap().join("main.luau");
        let expected = format!("first ({})", main.display());
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Error(text)] if text.contains(&expected)
        ));
        assert!(!manager.as_ref().unwrap().has_alias("second"));
    }
}
