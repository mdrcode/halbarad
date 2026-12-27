use std::path::PathBuf;

use crate::manager::{PreparedAddGit, PreparedAddLocal, PreparedUpdate};
use crate::{PackageKind, PackageManager, ResolvedPackage, UpdateOutcome};
use halbarad_engine::{EngineAction, TelnetEngine};
use halbarad_script::{ScriptChange, ScriptChangeOutcome, ScriptedEngine};

use super::PackageRequest;
use super::lifecycle_notice;
use super::state::{
    LoadedScript, PackageLoadState, PackageRuntimeState, package_identity, script_identity,
};

const ADD_LOCAL_HINT: &str = "If unable to add, you can try cloning the repo externally and referencing it via /packages add-local <path>";

pub(super) enum PackagePreparation {
    Actions(Vec<EngineAction>),
    AddGit(PreparedAddGit),
    AddLocal(PreparedAddLocal),
    Update(Vec<PreparedUpdateItem>),
}

pub(super) enum PreparedUpdateItem {
    Action(EngineAction),
    Prepared(PreparedUpdate),
}

pub(super) fn execute_sync(
    request: PackageRequest,
    manager: Option<&mut PackageManager>,
    session: &mut ScriptedEngine<TelnetEngine>,
    loaded_packages: &mut PackageRuntimeState,
) -> Vec<EngineAction> {
    match request {
        PackageRequest::List => list(manager.as_deref(), loaded_packages),
        PackageRequest::Info(alias) => info(manager.as_deref(), loaded_packages, &alias),
        PackageRequest::Remove(alias) => match manager {
            Some(manager) => remove(manager, session, loaded_packages, &alias),
            None => vec![package_storage_unavailable()],
        },
        PackageRequest::Load(alias) => match manager {
            Some(manager) => load(manager, session, loaded_packages, &alias),
            None => vec![package_storage_unavailable()],
        },
        PackageRequest::Reload(alias) => match manager {
            Some(manager) => reload(manager, session, loaded_packages, &alias),
            None => vec![package_storage_unavailable()],
        },
        PackageRequest::Add { .. }
        | PackageRequest::AddLocal { .. }
        | PackageRequest::Check(_)
        | PackageRequest::Update(_) => {
            unreachable!("background package request routed to execute_sync")
        }
    }
}

pub(super) async fn prepare(
    request: PackageRequest,
    manager: Option<PackageManager>,
) -> PackagePreparation {
    match (request, manager) {
        (PackageRequest::Add { source, alias }, Some(mut manager)) => {
            match manager.prepare_add_git(&source, alias.as_deref()).await {
                Ok(prepared) => PackagePreparation::AddGit(prepared),
                Err(error) => PackagePreparation::Actions(vec![EngineAction::Error(format!(
                    "add failed: {error}\n{ADD_LOCAL_HINT}"
                ))]),
            }
        }
        (PackageRequest::AddLocal { path, alias }, Some(manager)) => {
            match manager.prepare_add_local(&path, alias.as_deref()) {
                Ok(prepared) => PackagePreparation::AddLocal(prepared),
                Err(error) => PackagePreparation::Actions(vec![EngineAction::Error(format!(
                    "add-local failed: {error}"
                ))]),
            }
        }
        (PackageRequest::Check(alias), Some(manager)) => {
            PackagePreparation::Actions(check(&manager, alias.as_deref()).await)
        }
        (PackageRequest::Update(target), Some(mut manager)) => {
            prepare_update_command(&mut manager, target).await
        }
        (
            PackageRequest::Add { .. }
            | PackageRequest::AddLocal { .. }
            | PackageRequest::Check(_)
            | PackageRequest::Update(_),
            None,
        ) => PackagePreparation::Actions(vec![package_storage_unavailable()]),
        _ => unreachable!("synchronous package request routed to prepare"),
    }
}

pub(super) fn apply(
    prepared: PackagePreparation,
    manager: &mut Option<PackageManager>,
    session: &mut ScriptedEngine<TelnetEngine>,
    loaded_packages: &mut PackageRuntimeState,
) -> Vec<EngineAction> {
    let Some(manager) = manager.as_mut() else {
        return match prepared {
            PackagePreparation::Actions(actions) => actions,
            PackagePreparation::AddGit(_)
            | PackagePreparation::AddLocal(_)
            | PackagePreparation::Update(_) => vec![package_storage_unavailable()],
        };
    };
    match prepared {
        PackagePreparation::Actions(actions) => actions,
        PackagePreparation::AddGit(prepared) => match manager.commit_add_git(prepared) {
            Ok(package) => finish_add(manager, session, loaded_packages, package),
            Err(error) => vec![EngineAction::Error(format!("add failed: {error}"))],
        },
        PackagePreparation::AddLocal(prepared) => match manager.commit_add_local(prepared) {
            Ok(package) => finish_add(manager, session, loaded_packages, package),
            Err(error) => vec![EngineAction::Error(format!("add-local failed: {error}"))],
        },
        PackagePreparation::Update(items) => {
            apply_update_items(manager, session, loaded_packages, items)
        }
    }
}

pub(super) fn storage_unavailable_action() -> EngineAction {
    package_storage_unavailable()
}

fn package_storage_unavailable() -> EngineAction {
    EngineAction::Error("package storage is not configured".to_owned())
}

pub(super) fn load_all(
    manager: Option<&PackageManager>,
    loaded_packages: &mut PackageRuntimeState,
    session: &mut ScriptedEngine<TelnetEngine>,
) -> Vec<EngineAction> {
    loaded_packages.clear_all();
    let Some(manager) = manager else {
        return Vec::new();
    };
    let mut actions = Vec::new();
    for (alias, result) in manager.resolve_all() {
        let package = match result {
            Ok(package) => package,
            Err(error) => {
                let reason = error.to_string();
                loaded_packages.mark_failed(alias.clone(), reason.clone());
                actions.push(EngineAction::Error(format!(
                    "package {alias} failed: {reason}"
                )));
                continue;
            }
        };
        match apply_package_script_set(&alias, "Loaded", &package, &[], session, loaded_packages) {
            Ok(mut applied) => actions.append(&mut applied),
            Err(PackageApplyError::Conflict(conflict)) => {
                let reason = conflict_reason(&conflict, loaded_packages);
                loaded_packages.mark_failed(alias.clone(), reason.clone());
                actions.push(EngineAction::Warning(format!(
                    "package {alias} not loaded: {reason}; run /reset then /packages load {alias}"
                )));
            }
            Err(PackageApplyError::Apply(error)) => {
                loaded_packages.mark_failed(alias.clone(), error.clone());
                actions.push(EngineAction::Error(format!(
                    "package {alias} failed: {error}"
                )));
            }
        }
    }
    actions
}

pub fn package_loaded_scripts(package: &ResolvedPackage) -> Vec<LoadedScript> {
    package
        .scripts
        .iter()
        .map(|script| LoadedScript {
            name: script.name.clone(),
            path: script.path.clone(),
        })
        .collect()
}

pub fn first_loaded_conflict(
    session: &ScriptedEngine<TelnetEngine>,
    package: &ResolvedPackage,
    allowed: &[PathBuf],
) -> Option<PathBuf> {
    let loaded = session.loaded_script_paths_in_order();
    package
        .scripts
        .iter()
        .map(|script| script.path.clone())
        .find(|path| !allowed.contains(path) && loaded.contains(path))
}

pub fn conflict_reason(path: &std::path::Path, runtime: &PackageRuntimeState) -> String {
    format!("script already loaded: {}", script_identity(path, runtime))
}

fn conflict_message(alias: &str, path: &std::path::Path, runtime: &PackageRuntimeState) -> String {
    format!(
        "cannot load package {alias}: {}; run /reset first",
        conflict_reason(path, runtime)
    )
}

enum PackageApplyError {
    Conflict(PathBuf),
    Apply(String),
}

fn apply_package_changes(
    alias: &str,
    verb: &str,
    package: &ResolvedPackage,
    changes: Vec<ScriptChange>,
    session: &mut ScriptedEngine<TelnetEngine>,
    loaded_packages: &mut PackageRuntimeState,
) -> Result<Vec<EngineAction>, PackageApplyError> {
    let outcome = session
        .apply_script_changes(&changes)
        .map_err(PackageApplyError::Apply)?;
    loaded_packages.mark_loaded(alias.to_owned(), package_loaded_scripts(package));
    let mut actions = Vec::new();
    extend_outcome_actions(alias, verb, outcome, &mut actions);
    Ok(actions)
}

fn apply_package_script_set(
    alias: &str,
    verb: &str,
    package: &ResolvedPackage,
    old_scripts: &[LoadedScript],
    session: &mut ScriptedEngine<TelnetEngine>,
    loaded_packages: &mut PackageRuntimeState,
) -> Result<Vec<EngineAction>, PackageApplyError> {
    let old_paths = old_scripts
        .iter()
        .map(|script| script.path.clone())
        .collect::<Vec<_>>();
    if let Some(conflict) = first_loaded_conflict(session, package, &old_paths) {
        return Err(PackageApplyError::Conflict(conflict));
    }
    apply_package_changes(
        alias,
        verb,
        package,
        build_script_changes(old_scripts, package),
        session,
        loaded_packages,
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
        let identity = package_identity(alias, &applied.path);
        actions.push(lifecycle_notice(
            verb,
            &identity,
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

fn finish_add(
    manager: &mut PackageManager,
    session: &mut ScriptedEngine<TelnetEngine>,
    loaded_packages: &mut PackageRuntimeState,
    package: ResolvedPackage,
) -> Vec<EngineAction> {
    let alias = package.alias.clone();
    let mut actions =
        match apply_package_script_set(&alias, "Loaded", &package, &[], session, loaded_packages) {
            Ok(actions) => return actions,
            Err(PackageApplyError::Conflict(conflict)) => vec![EngineAction::Error(format!(
                "load failed for {alias}: {}",
                conflict_message(&alias, &conflict, loaded_packages)
            ))],
            Err(PackageApplyError::Apply(error)) => vec![EngineAction::Error(format!(
                "load failed for {alias}: {error}"
            ))],
        };
    if let Err(rollback_error) = manager.remove(&alias) {
        actions.push(EngineAction::Error(format!(
            "rollback failed for {alias}: {rollback_error}"
        )));
    }
    loaded_packages.clear(&alias);
    actions
}

fn remove(
    manager: &mut PackageManager,
    session: &ScriptedEngine<TelnetEngine>,
    loaded_packages: &mut PackageRuntimeState,
    alias: &str,
) -> Vec<EngineAction> {
    if !session.scripts().is_empty() {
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
    session: &mut ScriptedEngine<TelnetEngine>,
    loaded_packages: &mut PackageRuntimeState,
    alias: &str,
) -> Vec<EngineAction> {
    if loaded_packages.is_loaded(alias) {
        return vec![EngineAction::Warning(format!(
            "package already loaded: {alias}"
        ))];
    }
    let package = match manager.resolve(alias) {
        Ok(package) => package,
        Err(error) => {
            let reason = error.to_string();
            if manager.has_alias(alias) {
                loaded_packages.mark_failed(alias.to_owned(), reason.clone());
            }
            return vec![EngineAction::Error(format!("load failed: {reason}"))];
        }
    };
    match apply_package_script_set(alias, "Loaded", &package, &[], session, loaded_packages) {
        Ok(actions) => actions,
        Err(PackageApplyError::Conflict(conflict)) => {
            let reason = conflict_reason(&conflict, loaded_packages);
            loaded_packages.mark_failed(alias.to_owned(), reason.clone());
            vec![EngineAction::Error(format!(
                "load failed: cannot load package {alias}: {reason}; run /reset first"
            ))]
        }
        Err(PackageApplyError::Apply(error)) => {
            loaded_packages.mark_failed(alias.to_owned(), error.clone());
            vec![EngineAction::Error(format!("load failed: {error}"))]
        }
    }
}

fn reload(
    manager: &PackageManager,
    session: &mut ScriptedEngine<TelnetEngine>,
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
    match apply_package_script_set(
        alias,
        "Reloaded",
        &package,
        &old_scripts,
        session,
        loaded_packages,
    ) {
        Ok(actions) => actions,
        Err(PackageApplyError::Conflict(conflict)) => vec![EngineAction::Error(format!(
            "reload failed: {}",
            conflict_message(alias, &conflict, loaded_packages)
        ))],
        Err(PackageApplyError::Apply(error)) => {
            vec![EngineAction::Error(format!("reload failed: {error}"))]
        }
    }
}

fn selected_package_aliases(
    manager: &PackageManager,
    alias: Option<String>,
) -> Result<Vec<String>, EngineAction> {
    match alias {
        Some(alias) => {
            if !manager.has_alias(&alias) {
                return Err(EngineAction::Error(format!("package not found: {alias}")));
            }
            Ok(vec![alias])
        }
        None => Ok(manager
            .aliases()
            .into_iter()
            .filter(|alias| !manager.is_local(alias))
            .collect()),
    }
}

async fn check(manager: &PackageManager, alias: Option<&str>) -> Vec<EngineAction> {
    let targets = match selected_package_aliases(manager, alias.map(str::to_owned)) {
        Ok(targets) => targets,
        Err(action) => return vec![action],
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

async fn prepare_update_command(
    manager: &mut PackageManager,
    target: Option<String>,
) -> PackagePreparation {
    let target = target;
    let targets = match selected_package_aliases(manager, target) {
        Ok(targets) => targets,
        Err(action) => return PackagePreparation::Actions(vec![action]),
    };
    if targets.is_empty() {
        return PackagePreparation::Actions(vec![EngineAction::Notice(
            "no packages to update".to_owned(),
        )]);
    }
    let mut items = Vec::new();
    for alias in targets {
        if manager.is_local(&alias) {
            items.push(PreparedUpdateItem::Action(EngineAction::Warning(format!(
                "local packages do not update from a remote: {alias}"
            ))));
            continue;
        }
        match manager.prepare_update(&alias).await {
            Ok(prepared) => items.push(PreparedUpdateItem::Prepared(prepared)),
            Err(error) => items.push(PreparedUpdateItem::Action(EngineAction::Error(format!(
                "update failed for {alias}: {error}"
            )))),
        }
    }
    PackagePreparation::Update(items)
}

fn apply_update_items(
    manager: &mut PackageManager,
    session: &mut ScriptedEngine<TelnetEngine>,
    loaded_packages: &mut PackageRuntimeState,
    items: Vec<PreparedUpdateItem>,
) -> Vec<EngineAction> {
    let mut actions = Vec::new();
    for item in items {
        match item {
            PreparedUpdateItem::Action(action) => actions.push(action),
            PreparedUpdateItem::Prepared(prepared) => {
                let alias = prepared.outcome.alias.clone();
                match manager.commit_update(prepared) {
                    Ok(outcome) => apply_update_outcome(
                        manager,
                        session,
                        loaded_packages,
                        outcome,
                        &mut actions,
                    ),
                    Err(error) => actions.push(EngineAction::Error(format!(
                        "update failed for {alias}: {error}"
                    ))),
                }
            }
        }
    }
    actions
}

fn update_failure_action(
    manager: &mut PackageManager,
    alias: &str,
    old_commit: &str,
    mut message: String,
) -> EngineAction {
    if let Err(rollback_error) = manager.rollback_git_update(alias, old_commit) {
        message.push_str(&format!("; rollback failed: {rollback_error}"));
    }
    EngineAction::Error(message)
}

fn apply_update_outcome(
    manager: &mut PackageManager,
    session: &mut ScriptedEngine<TelnetEngine>,
    loaded_packages: &mut PackageRuntimeState,
    update_outcome: UpdateOutcome,
    actions: &mut Vec<EngineAction>,
) {
    let alias = update_outcome.alias.clone();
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
        return;
    }
    let old_scripts = loaded_packages.loaded(&alias).map(<[LoadedScript]>::to_vec);
    let Some(old_scripts) = old_scripts else {
        actions.push(EngineAction::Notice(format!("Updated: {transition}")));
        return;
    };
    match apply_package_script_set(
        &alias,
        "Updated",
        &update_outcome.package,
        &old_scripts,
        session,
        loaded_packages,
    ) {
        Ok(mut applied) => {
            actions.append(&mut applied);
            actions.push(EngineAction::Notice(format!("Commit: {transition}")));
        }
        Err(PackageApplyError::Conflict(conflict)) => {
            let message = format!(
                "update failed for {alias}: {}",
                conflict_message(&alias, &conflict, loaded_packages)
            );
            actions.push(update_failure_action(
                manager,
                &alias,
                &update_outcome.old_commit,
                message,
            ));
        }
        Err(PackageApplyError::Apply(error)) => {
            actions.push(update_failure_action(
                manager,
                &alias,
                &update_outcome.old_commit,
                format!("update failed for {alias}: {error}"),
            ));
        }
    }
}

fn short_commit(commit: &str) -> &str {
    &commit[..commit.len().min(7)]
}

#[cfg(test)]
mod tests {
    use std::future::Future;
    use std::path::Path;
    use std::pin::Pin;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use crate::runtime::PackageRuntime;
    use crate::{GitBackend, PackageLoadState, PackageRequest, Registry, SystemGit};
    use halbarad_engine::{Engine, EngineEvent, TelnetEngine};
    use halbarad_protocol::{ProtocolEvent, ServerLine};
    use halbarad_script::ScriptedEngine;

    use super::*;

    trait SessionEngine {
        fn engine(&self) -> &ScriptedEngine<TelnetEngine>;
        fn engine_mut(&mut self) -> &mut ScriptedEngine<TelnetEngine>;
    }

    impl SessionEngine for ScriptedEngine<TelnetEngine> {
        fn engine(&self) -> &ScriptedEngine<TelnetEngine> {
            self
        }

        fn engine_mut(&mut self) -> &mut ScriptedEngine<TelnetEngine> {
            self
        }
    }

    fn session() -> ScriptedEngine<TelnetEngine> {
        ScriptedEngine::new(TelnetEngine::new()).unwrap()
    }

    async fn execute(
        request: PackageRequest,
        runtime: &mut PackageRuntime,
        session: &mut ScriptedEngine<TelnetEngine>,
    ) -> Vec<EngineAction> {
        let mut actions = runtime.execute(request, session);
        if runtime.is_busy() {
            let result = runtime.wait_operation().await;
            actions.extend(runtime.finish_operation(result, session));
        }
        actions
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
        ) -> Pin<Box<dyn Future<Output = crate::Result<()>> + Send + 'a>> {
            Box::pin(async { Ok(()) })
        }

        fn ls_remote_default_commit<'a>(
            &'a self,
            _source: &'a str,
        ) -> Pin<Box<dyn Future<Output = crate::Result<String>> + Send + 'a>> {
            Box::pin(async move { Ok(self.commit.lock().unwrap().clone()) })
        }

        fn fetch_commit<'a>(
            &'a self,
            _source: &'a str,
            _mirror: &'a Path,
            _commit: &'a str,
        ) -> Pin<Box<dyn Future<Output = crate::Result<()>> + Send + 'a>> {
            Box::pin(async { Ok(()) })
        }

        fn checkout_commit<'a>(
            &'a self,
            _mirror: &'a Path,
            _commit: &'a str,
            destination: &'a Path,
        ) -> Pin<Box<dyn Future<Output = crate::Result<()>> + Send + 'a>> {
            Box::pin(async move {
                let main = self.main.lock().unwrap().clone();
                std::fs::create_dir_all(destination)?;
                std::fs::write(
                    destination.join("halbarad-package.toml"),
                    "schema = 1\nscripts = [\"main.luau\"]\n",
                )?;
                std::fs::write(destination.join("main.luau"), main)?;
                Ok(())
            })
        }
    }

    struct BlockingGit {
        commit: String,
        started: tokio::sync::Notify,
    }

    impl GitBackend for BlockingGit {
        fn check_version<'a>(
            &'a self,
        ) -> Pin<Box<dyn Future<Output = crate::Result<()>> + Send + 'a>> {
            Box::pin(async { Ok(()) })
        }

        fn ls_remote_default_commit<'a>(
            &'a self,
            _source: &'a str,
        ) -> Pin<Box<dyn Future<Output = crate::Result<String>> + Send + 'a>> {
            let commit = self.commit.clone();
            Box::pin(async move { Ok(commit) })
        }

        fn fetch_commit<'a>(
            &'a self,
            _source: &'a str,
            _mirror: &'a Path,
            _commit: &'a str,
        ) -> Pin<Box<dyn Future<Output = crate::Result<()>> + Send + 'a>> {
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
        ) -> Pin<Box<dyn Future<Output = crate::Result<()>> + Send + 'a>> {
            Box::pin(async { Err("unexpected checkout".into()) })
        }
    }

    fn local_package(script: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("halbarad-package.toml"),
            "schema = 1\nscripts = [\"main.luau\"]\n",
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
            format!("schema = 1\nscripts = [{names}]\n"),
        )
        .unwrap();
        for (name, source) in scripts {
            std::fs::write(dir.path().join(name), source).unwrap();
        }
        dir
    }

    #[tokio::test]
    async fn local_package_commands_list_info_load_reload_and_remove() {
        let home = tempfile::tempdir().unwrap();
        let package = local_package(r#"trigger_literal("hello", function() print("old") end)"#);
        let mut runtime =
            PackageRuntime::open(home.path().to_path_buf(), Arc::new(SystemGit::new())).unwrap();
        let mut session = session();

        let actions = execute(PackageRequest::List, &mut runtime, &mut session).await;
        assert_eq!(
            actions,
            [EngineAction::Notice("no packages installed".to_owned())]
        );

        let actions = execute(
            PackageRequest::AddLocal {
                path: package.path().to_path_buf(),
                alias: Some("dev".to_owned()),
            },
            &mut runtime,
            &mut session,
        )
        .await;
        assert!(actions.iter().any(|action| matches!(
            action,
            EngineAction::Notice(text) if text.starts_with("Loaded: dev (")
        )));
        assert!(runtime.is_loaded("dev"));
        assert_eq!(session.engine().scripts().len(), 1);

        let actions = execute(PackageRequest::List, &mut runtime, &mut session).await;
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Notice(text)] if text.starts_with("dev local ") && text.contains("(loaded)")
        ));

        let actions = execute(
            PackageRequest::Info("dev".to_owned()),
            &mut runtime,
            &mut session,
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

        std::fs::write(
            package.path().join("main.luau"),
            r#"trigger_literal("hello", function() print("new") end)"#,
        )
        .unwrap();
        let actions = execute(
            PackageRequest::Reload("dev".to_owned()),
            &mut runtime,
            &mut session,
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
            PackageRequest::Remove("dev".to_owned()),
            &mut runtime,
            &mut session,
        )
        .await;
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Warning(text)] if text.contains("/reset")
        ));

        let _ = session.reset_vm().unwrap();
        runtime.clear_loaded();
        let actions = execute(
            PackageRequest::Remove("dev".to_owned()),
            &mut runtime,
            &mut session,
        )
        .await;
        assert_eq!(actions, [EngineAction::Notice("Removed: dev".to_owned())]);
        assert!(runtime.manager.as_ref().unwrap().aliases().is_empty());
    }

    #[tokio::test]
    async fn load_refuses_when_manifest_script_is_already_loaded_raw() {
        let home = tempfile::tempdir().unwrap();
        let package = local_package("marker = 1");
        let mut runtime =
            PackageRuntime::open(home.path().to_path_buf(), Arc::new(SystemGit::new())).unwrap();
        let resolved = runtime
            .manager
            .as_mut()
            .unwrap()
            .add_local(package.path(), Some("dev"))
            .unwrap();
        let mut session = session();
        session
            .engine_mut()
            .load_script_strict(&resolved.scripts[0].path)
            .unwrap();

        let actions = execute(PackageRequest::List, &mut runtime, &mut session).await;
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Notice(text)] if text.starts_with("dev local ") && !text.contains("(loaded)")
        ));

        let actions = execute(
            PackageRequest::Load("dev".to_owned()),
            &mut runtime,
            &mut session,
        )
        .await;
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Error(text)]
                if text.contains("script already loaded") && text.contains("/reset")
        ));
        assert!(!runtime.is_loaded("dev"));
        assert!(matches!(
            runtime.state("dev"),
            PackageLoadState::Failed(reason) if reason.contains("script already loaded")
        ));
        assert!(runtime.manager.as_ref().unwrap().has_alias("dev"));

        let actions = execute(PackageRequest::List, &mut runtime, &mut session).await;
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Notice(text)] if text.contains("(load failed)")
        ));
        let actions = execute(
            PackageRequest::Info("dev".to_owned()),
            &mut runtime,
            &mut session,
        )
        .await;
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Notice(text)]
                if text.contains("state: load failed: script already loaded:")
        ));

        let actions = execute(
            PackageRequest::Remove("dev".to_owned()),
            &mut runtime,
            &mut session,
        )
        .await;
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Warning(text)] if text.contains("/reset")
        ));
    }

    #[tokio::test]
    async fn load_preserves_loaded_state_on_resolve_failure_and_ignores_missing_alias() {
        let home = tempfile::tempdir().unwrap();
        let package = local_package("marker = 1");
        let mut runtime =
            PackageRuntime::open(home.path().to_path_buf(), Arc::new(SystemGit::new())).unwrap();
        let mut session = session();
        execute(
            PackageRequest::AddLocal {
                path: package.path().to_path_buf(),
                alias: Some("dev".to_owned()),
            },
            &mut runtime,
            &mut session,
        )
        .await;
        assert!(runtime.is_loaded("dev"));
        assert_eq!(session.engine().scripts().len(), 1);

        std::fs::remove_file(package.path().join("halbarad-package.toml")).unwrap();
        let actions = execute(
            PackageRequest::Load("dev".to_owned()),
            &mut runtime,
            &mut session,
        )
        .await;
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Warning(text)] if text.contains("package already loaded: dev")
        ));
        assert!(runtime.is_loaded("dev"));
        assert_eq!(session.engine().scripts().len(), 1);

        let actions = execute(
            PackageRequest::Load("missing".to_owned()),
            &mut runtime,
            &mut session,
        )
        .await;
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Error(text)] if text.contains("package not found")
        ));
        assert_eq!(runtime.state("missing"), PackageLoadState::NotLoaded);
    }

    #[tokio::test]
    async fn package_load_runs_immediate_callbacks_after_load_notice() {
        let home = tempfile::tempdir().unwrap();
        let package = local_package(r#"connection.on_connect(function() print("hook") end)"#);
        let mut runtime =
            PackageRuntime::open(home.path().to_path_buf(), Arc::new(SystemGit::new())).unwrap();
        let mut session = session();
        session.engine_mut().connection_connected();

        let actions = execute(
            PackageRequest::AddLocal {
                path: package.path().to_path_buf(),
                alias: Some("dev".to_owned()),
            },
            &mut runtime,
            &mut session,
        )
        .await;

        let loaded_index = actions
            .iter()
            .position(|action| {
                matches!(
                    action,
                    EngineAction::Notice(text) if text.starts_with("Loaded: dev (")
                )
            })
            .expect("load notice");
        let callback_index = actions
            .iter()
            .position(|action| {
                matches!(
                    action,
                    EngineAction::ScriptOutput(text) if text == "hook"
                )
            })
            .expect("callback action");
        assert!(
            loaded_index < callback_index,
            "expected load notice before callback action: {actions:?}"
        );
    }

    #[tokio::test]
    async fn add_local_rolls_back_registration_when_script_fails_to_load() {
        let home = tempfile::tempdir().unwrap();
        let package = local_package("function (");
        let mut runtime =
            PackageRuntime::open(home.path().to_path_buf(), Arc::new(SystemGit::new())).unwrap();
        let mut session = session();
        let actions = execute(
            PackageRequest::AddLocal {
                path: package.path().to_path_buf(),
                alias: Some("broken".to_owned()),
            },
            &mut runtime,
            &mut session,
        )
        .await;
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Error(text)] if text.contains("load failed for broken")
        ));
        assert!(runtime.manager.as_ref().unwrap().aliases().is_empty());
        assert!(!runtime.is_loaded("broken"));
        assert!(session.engine().scripts().is_empty());
    }

    #[tokio::test]
    async fn prepare_add_does_not_register_until_apply() {
        let home = tempfile::tempdir().unwrap();
        let git = Arc::new(FakeGit::new(COMMIT_A, "print('a')"));
        let mut runtime = PackageRuntime::open(home.path().to_path_buf(), git).unwrap();
        let mut session = session();

        let actions = runtime.execute(
            PackageRequest::Add {
                source: "https://example.test/acme/tools".to_owned(),
                alias: Some("tools".to_owned()),
            },
            &mut session,
        );
        assert!(actions.is_empty());
        assert!(runtime.is_busy());
        assert!(runtime.manager.as_ref().unwrap().aliases().is_empty());
        assert!(
            Registry::load(&home.path().join("packages.toml"))
                .unwrap()
                .git
                .is_empty()
        );

        let result = runtime.wait_operation().await;
        assert!(runtime.manager.as_ref().unwrap().aliases().is_empty());
        let actions = runtime.finish_operation(result, &mut session);
        assert!(actions.iter().any(|action| matches!(
            action,
            EngineAction::Notice(text) if text.starts_with("Loaded: tools (")
        )));
        assert!(runtime.is_loaded("tools"));
        assert_eq!(
            Registry::load(&home.path().join("packages.toml"))
                .unwrap()
                .git
                .get("tools")
                .map(|entry| entry.commit.as_str()),
            Some(COMMIT_A)
        );
    }

    #[tokio::test]
    async fn prepared_update_applies_against_current_loaded_state() {
        let home = tempfile::tempdir().unwrap();
        let git = Arc::new(FakeGit::new(COMMIT_A, "print('old')"));
        let mut runtime = PackageRuntime::open(home.path().to_path_buf(), git.clone()).unwrap();
        let mut session = session();

        execute(
            PackageRequest::Add {
                source: "https://example.test/acme/tools".to_owned(),
                alias: Some("tools".to_owned()),
            },
            &mut runtime,
            &mut session,
        )
        .await;
        assert!(runtime.is_loaded("tools"));

        git.set(COMMIT_B, "print('new')");
        let actions = runtime.execute(
            PackageRequest::Update(Some("tools".to_owned())),
            &mut session,
        );
        assert!(actions.is_empty());
        let result = runtime.wait_operation().await;
        assert_eq!(
            runtime.manager.as_ref().unwrap().registry().git["tools"].commit,
            COMMIT_A
        );
        assert_eq!(
            Registry::load(&home.path().join("packages.toml"))
                .unwrap()
                .git["tools"]
                .commit,
            COMMIT_A
        );

        session = self::session();
        runtime.clear_loaded();
        let actions = runtime.finish_operation(result, &mut session);
        assert!(actions.iter().any(|action| matches!(
            action,
            EngineAction::Notice(text) if text.starts_with("Updated: tools (")
        )));
        assert!(!actions.iter().any(|action| matches!(
            action,
            EngineAction::Notice(text) if text.starts_with("Commit: ")
        )));
        assert_eq!(
            runtime.manager.as_ref().unwrap().registry().git["tools"].commit,
            COMMIT_B
        );
        assert!(!runtime.is_loaded("tools"));
        assert!(session.engine().scripts().is_empty());
    }

    #[tokio::test]
    async fn update_replaces_loaded_script_and_rolls_back_on_load_failure() {
        let home = tempfile::tempdir().unwrap();
        let git = Arc::new(FakeGit::new(
            COMMIT_A,
            r#"trigger_literal("hello", function() print("old") end)"#,
        ));
        let mut runtime = PackageRuntime::open(home.path().to_path_buf(), git.clone()).unwrap();
        let mut session = session();

        let actions = execute(
            PackageRequest::Add {
                source: "https://example.test/acme/tools".to_owned(),
                alias: Some("tools".to_owned()),
            },
            &mut runtime,
            &mut session,
        )
        .await;
        assert!(actions.iter().any(|action| matches!(
            action,
            EngineAction::Notice(text) if text.starts_with("Loaded: tools (")
        )));
        let old_entry = runtime.state.loaded("tools").unwrap()[0].path.clone();

        git.set(COMMIT_B, "function (");
        let actions = execute(
            PackageRequest::Update(Some("tools".to_owned())),
            &mut runtime,
            &mut session,
        )
        .await;
        assert!(actions.iter().any(|action| matches!(
            action,
            EngineAction::Error(text) if text.contains("update failed for tools")
        )));
        assert_eq!(runtime.state.loaded("tools").unwrap()[0].path, old_entry);
        assert_eq!(
            runtime
                .manager
                .as_ref()
                .unwrap()
                .resolve("tools")
                .unwrap()
                .kind,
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
            PackageRequest::Update(Some("tools".to_owned())),
            &mut runtime,
            &mut session,
        )
        .await;
        assert!(actions.iter().any(|action| matches!(
            action,
            EngineAction::Notice(text) if text.starts_with("Updated: tools (")
        )));
        assert_ne!(runtime.state.loaded("tools").unwrap()[0].path, old_entry);
        assert_eq!(
            runtime
                .manager
                .as_ref()
                .unwrap()
                .resolve("tools")
                .unwrap()
                .kind,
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
        let mut runtime =
            PackageRuntime::open(home.path().to_path_buf(), Arc::new(SystemGit::new())).unwrap();
        let mut session = session();
        execute(
            PackageRequest::AddLocal {
                path: package.path().to_path_buf(),
                alias: Some("dev".to_owned()),
            },
            &mut runtime,
            &mut session,
        )
        .await;
        let actions = execute(
            PackageRequest::Check(Some("dev".to_owned())),
            &mut runtime,
            &mut session,
        )
        .await;
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Warning(text)] if text.contains("local packages do not have remote")
        ));
        let actions = execute(
            PackageRequest::Update(Some("dev".to_owned())),
            &mut runtime,
            &mut session,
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
        let mut runtime =
            PackageRuntime::open(home.path().to_path_buf(), Arc::new(SystemGit::new())).unwrap();
        let mut session = session();

        let actions = execute(
            PackageRequest::AddLocal {
                path: package.path().to_path_buf(),
                alias: Some("bundle".to_owned()),
            },
            &mut runtime,
            &mut session,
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
            runtime
                .state
                .loaded("bundle")
                .unwrap()
                .iter()
                .map(|script| script.name.as_str())
                .collect::<Vec<_>>(),
            ["main.luau", "extra.luau"]
        );

        let actions = execute(
            PackageRequest::Info("bundle".to_owned()),
            &mut runtime,
            &mut session,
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
            PackageRequest::Reload("bundle".to_owned()),
            &mut runtime,
            &mut session,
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
            PackageRequest::Reload("bundle".to_owned()),
            &mut runtime,
            &mut session,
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
            "schema = 1\nscripts = [\"main.luau\", \"third.luau\"]\n",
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
            PackageRequest::Reload("bundle".to_owned()),
            &mut runtime,
            &mut session,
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
            runtime
                .state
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
        let mut runtime =
            PackageRuntime::open(home.path().to_path_buf(), Arc::new(SystemGit::new())).unwrap();
        let mut session = session();

        let actions = execute(
            PackageRequest::AddLocal {
                path: package.path().to_path_buf(),
                alias: Some("broken".to_owned()),
            },
            &mut runtime,
            &mut session,
        )
        .await;
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Error(text)] if text.contains("load failed for broken")
        ));
        assert!(runtime.manager.as_ref().unwrap().aliases().is_empty());
        assert!(!runtime.is_loaded("broken"));
        assert!(session.engine().scripts().is_empty());
    }

    #[tokio::test]
    async fn busy_runtime_rejects_commands_and_drop_aborts_job_lock() {
        let home = tempfile::tempdir().unwrap();
        let git = Arc::new(BlockingGit {
            commit: COMMIT_A.to_owned(),
            started: tokio::sync::Notify::new(),
        });
        let mut runtime = PackageRuntime::open(home.path().to_path_buf(), git.clone()).unwrap();
        let mut session = session();

        let actions = runtime.execute(
            PackageRequest::Add {
                source: "https://example.test/acme/tools".to_owned(),
                alias: None,
            },
            &mut session,
        );
        assert!(actions.is_empty());
        tokio::time::timeout(Duration::from_secs(1), git.started.notified())
            .await
            .unwrap();

        let actions = runtime.execute(PackageRequest::List, &mut session);
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Error(text)]
                if text.contains("another package operation is in progress")
        ));

        drop(runtime);
        let lock_path = home.path().join("packages").join(".lock");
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
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(released, "package lock remained held after runtime drop");
    }

    #[tokio::test]
    async fn add_local_conflict_names_existing_package_identity() {
        let home = tempfile::tempdir().unwrap();
        let package = local_multi_package(&[("main.luau", "x = 1")]);
        let mut runtime =
            PackageRuntime::open(home.path().to_path_buf(), Arc::new(SystemGit::new())).unwrap();
        let mut session = session();
        execute(
            PackageRequest::AddLocal {
                path: package.path().to_path_buf(),
                alias: Some("first".to_owned()),
            },
            &mut runtime,
            &mut session,
        )
        .await;

        let actions = execute(
            PackageRequest::AddLocal {
                path: package.path().to_path_buf(),
                alias: Some("second".to_owned()),
            },
            &mut runtime,
            &mut session,
        )
        .await;
        let main = package.path().canonicalize().unwrap().join("main.luau");
        let expected = format!("first ({})", main.display());
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Error(text)] if text.contains(&expected)
        ));
        assert!(!runtime.manager.as_ref().unwrap().has_alias("second"));
    }
}
