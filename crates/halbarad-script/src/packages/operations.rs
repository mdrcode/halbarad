use std::path::PathBuf;

use halbarad_package::{
    PackageKind, PackageManager, PreparedAddGit, PreparedAddLocal, PreparedUpdate, ResolvedPackage,
    UpdateOutcome,
};

use super::state::{
    LoadedScript, PackageLoadState, PackageLoadStates, package_identity, script_identity,
};
use super::{PackageHint, PackageOperation, PackageOutcome, lifecycle_notice};
use crate::engine::map_action;
use crate::host::ScriptHost;
use crate::host::changes::HostScriptChangeOutcome;
use crate::outcome::ScriptChange;

pub(crate) enum PackagePreparation {
    Actions(Vec<PackageOutcome>),
    AddGit(PreparedAddGit),
    AddLocal(PreparedAddLocal),
    Update(Vec<PreparedUpdateItem>),
}

pub(crate) enum PreparedUpdateItem {
    Action(PackageOutcome),
    Prepared(PreparedUpdate),
}

pub(crate) fn execute_sync(
    request: PackageOperation,
    manager: Option<&mut PackageManager>,
    session: &mut ScriptHost,
    loaded_packages: &mut PackageLoadStates,
) -> Vec<PackageOutcome> {
    match request {
        PackageOperation::List => list(manager.as_deref(), loaded_packages),
        PackageOperation::Info(alias) => info(manager.as_deref(), loaded_packages, &alias),
        PackageOperation::Remove(alias) => match manager {
            Some(manager) => remove(manager, session, loaded_packages, &alias),
            None => vec![package_storage_unavailable()],
        },
        PackageOperation::Load(alias) => match manager {
            Some(manager) => load(manager, session, loaded_packages, &alias),
            None => vec![package_storage_unavailable()],
        },
        PackageOperation::Reload(alias) => match manager {
            Some(manager) => reload(manager, session, loaded_packages, &alias),
            None => vec![package_storage_unavailable()],
        },
        PackageOperation::Add { .. }
        | PackageOperation::AddLocal { .. }
        | PackageOperation::Check(_)
        | PackageOperation::Update(_) => {
            unreachable!("background package request routed to execute_sync")
        }
    }
}

pub(crate) async fn prepare(
    request: PackageOperation,
    manager: Option<PackageManager>,
) -> PackagePreparation {
    match (request, manager) {
        (PackageOperation::Add { source, alias }, Some(mut manager)) => {
            match manager.prepare_add_git(&source, alias.as_deref()).await {
                Ok(prepared) => PackagePreparation::AddGit(prepared),
                Err(error) => PackagePreparation::Actions(vec![PackageOutcome::error_with_hint(
                    format!("add failed: {error}"),
                    Some(PackageHint::AddLocalFallback),
                )]),
            }
        }
        (PackageOperation::AddLocal { path, alias }, Some(manager)) => {
            match manager.prepare_add_local(&path, alias.as_deref()) {
                Ok(prepared) => PackagePreparation::AddLocal(prepared),
                Err(error) => PackagePreparation::Actions(vec![PackageOutcome::error(format!(
                    "add-local failed: {error}"
                ))]),
            }
        }
        (PackageOperation::Check(alias), Some(manager)) => {
            PackagePreparation::Actions(check(&manager, alias.as_deref()).await)
        }
        (PackageOperation::Update(target), Some(mut manager)) => {
            prepare_update_command(&mut manager, target).await
        }
        (
            PackageOperation::Add { .. }
            | PackageOperation::AddLocal { .. }
            | PackageOperation::Check(_)
            | PackageOperation::Update(_),
            None,
        ) => PackagePreparation::Actions(vec![package_storage_unavailable()]),
        _ => unreachable!("synchronous package request routed to prepare"),
    }
}

pub(crate) fn apply(
    prepared: PackagePreparation,
    manager: &mut Option<PackageManager>,
    session: &mut ScriptHost,
    loaded_packages: &mut PackageLoadStates,
) -> Vec<PackageOutcome> {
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
            Err(error) => vec![PackageOutcome::error(format!("add failed: {error}"))],
        },
        PackagePreparation::AddLocal(prepared) => match manager.commit_add_local(prepared) {
            Ok(package) => finish_add(manager, session, loaded_packages, package),
            Err(error) => vec![PackageOutcome::error(format!("add-local failed: {error}"))],
        },
        PackagePreparation::Update(items) => {
            apply_update_items(manager, session, loaded_packages, items)
        }
    }
}

pub(crate) fn storage_unavailable_action() -> PackageOutcome {
    package_storage_unavailable()
}

fn package_storage_unavailable() -> PackageOutcome {
    PackageOutcome::error("package storage is not configured")
}

pub(crate) fn load_all(
    manager: Option<&PackageManager>,
    loaded_packages: &mut PackageLoadStates,
    session: &mut ScriptHost,
) -> Vec<PackageOutcome> {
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
                actions.push(PackageOutcome::error(format!(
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
                actions.push(PackageOutcome::warning_with_hint(
                    format!("package {alias} not loaded: {reason}"),
                    Some(PackageHint::ResetVmThenLoad { alias }),
                ));
            }
            Err(PackageApplyError::Apply(error)) => {
                loaded_packages.mark_failed(alias.clone(), error.clone());
                actions.push(PackageOutcome::error(format!(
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
    session: &ScriptHost,
    package: &ResolvedPackage,
    allowed: &[PathBuf],
) -> Option<PathBuf> {
    let loaded = session.loaded_paths_in_order();
    package
        .scripts
        .iter()
        .map(|script| script.path.clone())
        .find(|path| !allowed.contains(path) && loaded.contains(path))
}

pub fn conflict_reason(path: &std::path::Path, states: &PackageLoadStates) -> String {
    format!("script already loaded: {}", script_identity(path, states))
}

fn conflict_message(alias: &str, path: &std::path::Path, states: &PackageLoadStates) -> String {
    format!(
        "cannot load package {alias}: {}",
        conflict_reason(path, states)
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
    session: &mut ScriptHost,
    loaded_packages: &mut PackageLoadStates,
) -> Result<Vec<PackageOutcome>, PackageApplyError> {
    let outcome = session
        .apply_script_changes(&changes)
        .map_err(|error| PackageApplyError::Apply(format!("{error:#}")))?;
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
    session: &mut ScriptHost,
    loaded_packages: &mut PackageLoadStates,
) -> Result<Vec<PackageOutcome>, PackageApplyError> {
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
    outcome: HostScriptChangeOutcome,
    actions: &mut Vec<PackageOutcome>,
) {
    for applied in outcome.scripts {
        actions.extend(
            applied
                .actions
                .into_iter()
                .map(|action| PackageOutcome::Action(map_action(action))),
        );
        let identity = package_identity(alias, &applied.path);
        actions.push(PackageOutcome::Action(lifecycle_notice(
            verb,
            &identity,
            applied.banner.as_deref(),
        )));
        actions.extend(
            applied
                .callback_actions
                .into_iter()
                .map(|action| PackageOutcome::Action(map_action(action))),
        );
    }
    actions.extend(
        outcome
            .trailing_actions
            .into_iter()
            .map(|action| PackageOutcome::Action(map_action(action))),
    );
}

fn list(
    manager: Option<&PackageManager>,
    loaded_packages: &PackageLoadStates,
) -> Vec<PackageOutcome> {
    let Some(manager) = manager else {
        return vec![PackageOutcome::notice("no packages installed")];
    };
    let aliases = manager.aliases();
    if aliases.is_empty() {
        return vec![PackageOutcome::notice("no packages installed")];
    }
    aliases
        .into_iter()
        .map(|alias| match manager.resolve(&alias) {
            Ok(package) => list_line(&package, loaded_packages.state(&alias)),
            Err(error) => PackageOutcome::error(format!("package `{alias}`: {error}")),
        })
        .collect()
}

fn list_line(package: &ResolvedPackage, state: PackageLoadState<'_>) -> PackageOutcome {
    let suffix = match state {
        PackageLoadState::Loaded(_) => " (loaded)",
        PackageLoadState::Failed(_) => " (load failed)",
        PackageLoadState::NotLoaded => "",
    };
    match &package.kind {
        PackageKind::Git { source, commit } => PackageOutcome::notice(format!(
            "{} installed {} {}{}",
            package.alias,
            short_commit(commit),
            source,
            suffix
        )),
        PackageKind::Local { path } => PackageOutcome::notice(format!(
            "{} local {}{}",
            package.alias,
            path.display(),
            suffix
        )),
    }
}

fn info(
    manager: Option<&PackageManager>,
    loaded_packages: &PackageLoadStates,
    alias: &str,
) -> Vec<PackageOutcome> {
    let Some(manager) = manager else {
        return vec![package_storage_unavailable()];
    };
    let package = match manager.resolve(alias) {
        Ok(package) => package,
        Err(error) => return vec![PackageOutcome::error(format!("info failed: {error}"))],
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
    vec![PackageOutcome::notice(lines.join("\n"))]
}

fn finish_add(
    manager: &mut PackageManager,
    session: &mut ScriptHost,
    loaded_packages: &mut PackageLoadStates,
    package: ResolvedPackage,
) -> Vec<PackageOutcome> {
    let alias = package.alias.clone();
    let mut actions =
        match apply_package_script_set(&alias, "Loaded", &package, &[], session, loaded_packages) {
            Ok(actions) => return actions,
            Err(PackageApplyError::Conflict(conflict)) => vec![PackageOutcome::error_with_hint(
                format!(
                    "load failed for {alias}: {}",
                    conflict_message(&alias, &conflict, loaded_packages)
                ),
                Some(PackageHint::ResetVm),
            )],
            Err(PackageApplyError::Apply(error)) => vec![PackageOutcome::error(format!(
                "load failed for {alias}: {error}"
            ))],
        };
    if let Err(rollback_error) = manager.remove(&alias) {
        actions.push(PackageOutcome::error(format!(
            "rollback failed for {alias}: {rollback_error}"
        )));
    }
    loaded_packages.clear(&alias);
    actions
}

fn remove(
    manager: &mut PackageManager,
    session: &ScriptHost,
    loaded_packages: &mut PackageLoadStates,
    alias: &str,
) -> Vec<PackageOutcome> {
    if !session.scripts().is_empty() {
        return vec![PackageOutcome::warning_with_hint(
            "scripts loaded",
            Some(PackageHint::ResetVmBeforeRemove {
                alias: alias.to_owned(),
            }),
        )];
    }
    match manager.remove(alias) {
        Ok(()) => {
            loaded_packages.clear(alias);
            vec![PackageOutcome::notice(format!("Removed: {alias}"))]
        }
        Err(error) => vec![PackageOutcome::error(format!("remove failed: {error}"))],
    }
}

fn load(
    manager: &PackageManager,
    session: &mut ScriptHost,
    loaded_packages: &mut PackageLoadStates,
    alias: &str,
) -> Vec<PackageOutcome> {
    if loaded_packages.is_loaded(alias) {
        return vec![PackageOutcome::warning(format!(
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
            return vec![PackageOutcome::error(format!("load failed: {reason}"))];
        }
    };
    match apply_package_script_set(alias, "Loaded", &package, &[], session, loaded_packages) {
        Ok(actions) => actions,
        Err(PackageApplyError::Conflict(conflict)) => {
            let reason = conflict_reason(&conflict, loaded_packages);
            loaded_packages.mark_failed(alias.to_owned(), reason.clone());
            vec![PackageOutcome::error_with_hint(
                format!("load failed: cannot load package {alias}: {reason}"),
                Some(PackageHint::ResetVm),
            )]
        }
        Err(PackageApplyError::Apply(error)) => {
            loaded_packages.mark_failed(alias.to_owned(), error.clone());
            vec![PackageOutcome::error(format!("load failed: {error}"))]
        }
    }
}

fn reload(
    manager: &PackageManager,
    session: &mut ScriptHost,
    loaded_packages: &mut PackageLoadStates,
    alias: &str,
) -> Vec<PackageOutcome> {
    let package = match manager.resolve(alias) {
        Ok(package) => package,
        Err(error) => return vec![PackageOutcome::error(format!("reload failed: {error}"))],
    };
    let Some(old_scripts) = loaded_packages.loaded(alias).map(<[LoadedScript]>::to_vec) else {
        return vec![PackageOutcome::warning_with_hint(
            format!("package not loaded: {alias}"),
            Some(PackageHint::LoadPackage {
                alias: alias.to_owned(),
            }),
        )];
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
        Err(PackageApplyError::Conflict(conflict)) => vec![PackageOutcome::error_with_hint(
            format!(
                "reload failed: {}",
                conflict_message(alias, &conflict, loaded_packages)
            ),
            Some(PackageHint::ResetVm),
        )],
        Err(PackageApplyError::Apply(error)) => {
            vec![PackageOutcome::error(format!("reload failed: {error}"))]
        }
    }
}

fn selected_package_aliases(
    manager: &PackageManager,
    alias: Option<String>,
) -> Result<Vec<String>, PackageOutcome> {
    match alias {
        Some(alias) => {
            if !manager.has_alias(&alias) {
                return Err(PackageOutcome::error(format!("package not found: {alias}")));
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

async fn check(manager: &PackageManager, alias: Option<&str>) -> Vec<PackageOutcome> {
    let targets = match selected_package_aliases(manager, alias.map(str::to_owned)) {
        Ok(targets) => targets,
        Err(action) => return vec![action],
    };
    if targets.is_empty() {
        return vec![PackageOutcome::notice("no packages to check")];
    }
    let mut actions = Vec::new();
    for alias in targets {
        if manager.is_local(&alias) {
            actions.push(PackageOutcome::warning(format!(
                "local packages do not have remote update checks: {alias}"
            )));
            continue;
        }
        match manager.check_update(&alias).await {
            Ok(result) if result.update_available => {
                actions.push(PackageOutcome::notice(format!(
                    "Update available: {} ({} -> {})",
                    result.alias,
                    short_commit(&result.current),
                    short_commit(&result.latest)
                )));
            }
            Ok(result) => actions.push(PackageOutcome::notice(format!(
                "Up to date: {} ({})",
                result.alias,
                short_commit(&result.latest)
            ))),
            Err(error) => actions.push(PackageOutcome::error(format!(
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
        return PackagePreparation::Actions(vec![PackageOutcome::notice("no packages to update")]);
    }
    let mut items = Vec::new();
    for alias in targets {
        if manager.is_local(&alias) {
            items.push(PreparedUpdateItem::Action(PackageOutcome::warning(
                format!("local packages do not update from a remote: {alias}"),
            )));
            continue;
        }
        match manager.prepare_update(&alias).await {
            Ok(prepared) => items.push(PreparedUpdateItem::Prepared(prepared)),
            Err(error) => items.push(PreparedUpdateItem::Action(PackageOutcome::error(format!(
                "update failed for {alias}: {error}"
            )))),
        }
    }
    PackagePreparation::Update(items)
}

fn apply_update_items(
    manager: &mut PackageManager,
    session: &mut ScriptHost,
    loaded_packages: &mut PackageLoadStates,
    items: Vec<PreparedUpdateItem>,
) -> Vec<PackageOutcome> {
    let mut actions = Vec::new();
    for item in items {
        match item {
            PreparedUpdateItem::Action(action) => actions.push(action),
            PreparedUpdateItem::Prepared(prepared) => {
                let alias = prepared.alias().to_owned();
                match manager.commit_update(prepared) {
                    Ok(outcome) => apply_update_outcome(
                        manager,
                        session,
                        loaded_packages,
                        outcome,
                        &mut actions,
                    ),
                    Err(error) => actions.push(PackageOutcome::error(format!(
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
    hint: Option<PackageHint>,
) -> PackageOutcome {
    if let Err(rollback_error) = manager.rollback_git_update(alias, old_commit) {
        message.push_str(&format!("; rollback failed: {rollback_error}"));
    }
    PackageOutcome::error_with_hint(message, hint)
}

fn apply_update_outcome(
    manager: &mut PackageManager,
    session: &mut ScriptHost,
    loaded_packages: &mut PackageLoadStates,
    update_outcome: UpdateOutcome,
    actions: &mut Vec<PackageOutcome>,
) {
    let alias = update_outcome.alias.clone();
    let transition = format!(
        "{} ({} -> {})",
        alias,
        short_commit(&update_outcome.old_commit),
        short_commit(&update_outcome.new_commit)
    );
    if !update_outcome.changed {
        actions.push(PackageOutcome::notice(format!(
            "Up to date: {alias} ({})",
            short_commit(&update_outcome.new_commit)
        )));
        return;
    }
    let old_scripts = loaded_packages.loaded(&alias).map(<[LoadedScript]>::to_vec);
    let Some(old_scripts) = old_scripts else {
        actions.push(PackageOutcome::notice(format!("Updated: {transition}")));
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
            actions.push(PackageOutcome::notice(format!("Commit: {transition}")));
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
                Some(PackageHint::ResetVm),
            ));
        }
        Err(PackageApplyError::Apply(error)) => {
            actions.push(update_failure_action(
                manager,
                &alias,
                &update_outcome.old_commit,
                format!("update failed for {alias}: {error}"),
                None,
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

    use crate::{PackageLoadState, PackageOperation, ScriptedEngine};
    use halbarad_engine::{Engine, EngineAction, EngineEvent, TelnetEngine};
    use halbarad_package::{GitBackend, PackageManager, Result as PackageResult, SystemGit};
    use halbarad_protocol::{ProtocolEvent, ServerLine};

    use super::*;

    fn test_engine(home: &Path, git: Arc<dyn GitBackend>) -> ScriptedEngine<TelnetEngine> {
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine
            .open_package_runtime(home.to_path_buf(), git)
            .unwrap();
        engine
    }

    fn format_hint(message: String, hint: Option<PackageHint>) -> String {
        match hint {
            None => message,
            Some(PackageHint::ResetVm) => format!("{message}; run /reset first"),
            Some(PackageHint::ResetVmThenLoad { alias }) => {
                format!("{message}; run /reset then /packages load {alias}")
            }
            Some(PackageHint::ResetVmBeforeRemove { alias }) => {
                format!("{message}; run /reset before removing {alias}")
            }
            Some(PackageHint::LoadPackage { alias }) => {
                format!("{message}; run /packages load {alias}")
            }
            Some(PackageHint::AddLocalFallback) => format!(
                "{message}\nIf unable to add, you can try cloning the repo externally and referencing it via /packages add-local <path>"
            ),
        }
    }

    fn format_outcomes(outcomes: Vec<PackageOutcome>) -> Vec<EngineAction> {
        outcomes
            .into_iter()
            .map(|outcome| match outcome {
                PackageOutcome::Action(action) => action,
                PackageOutcome::Notice(text) => EngineAction::Notice(text),
                PackageOutcome::Warning { message, hint } => {
                    EngineAction::Warning(format_hint(message, hint))
                }
                PackageOutcome::Error { message, hint } => {
                    EngineAction::Error(format_hint(message, hint))
                }
            })
            .collect()
    }

    fn git_commit(manager: &PackageManager, alias: &str) -> String {
        manager
            .git_commit(alias)
            .unwrap_or_else(|| panic!("expected git package: {alias}"))
            .to_owned()
    }

    async fn execute(
        request: PackageOperation,
        engine: &mut ScriptedEngine<TelnetEngine>,
    ) -> Vec<EngineAction> {
        let mut actions = format_outcomes(engine.execute_package_operation(request));
        if engine.package_is_busy() {
            let result = engine.wait_package_job().await;
            actions.extend(format_outcomes(engine.finish_package_job(result)));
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
        ) -> Pin<Box<dyn Future<Output = PackageResult<()>> + Send + 'a>> {
            Box::pin(async { Ok(()) })
        }

        fn ls_remote_default_commit<'a>(
            &'a self,
            _source: &'a str,
        ) -> Pin<Box<dyn Future<Output = PackageResult<String>> + Send + 'a>> {
            Box::pin(async move { Ok(self.commit.lock().unwrap().clone()) })
        }

        fn fetch_commit<'a>(
            &'a self,
            _source: &'a str,
            _mirror: &'a Path,
            _commit: &'a str,
        ) -> Pin<Box<dyn Future<Output = PackageResult<()>> + Send + 'a>> {
            Box::pin(async { Ok(()) })
        }

        fn checkout_commit<'a>(
            &'a self,
            _mirror: &'a Path,
            _commit: &'a str,
            destination: &'a Path,
        ) -> Pin<Box<dyn Future<Output = PackageResult<()>> + Send + 'a>> {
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
        ) -> Pin<Box<dyn Future<Output = PackageResult<()>> + Send + 'a>> {
            Box::pin(async { Ok(()) })
        }

        fn ls_remote_default_commit<'a>(
            &'a self,
            _source: &'a str,
        ) -> Pin<Box<dyn Future<Output = PackageResult<String>> + Send + 'a>> {
            let commit = self.commit.clone();
            Box::pin(async move { Ok(commit) })
        }

        fn fetch_commit<'a>(
            &'a self,
            _source: &'a str,
            _mirror: &'a Path,
            _commit: &'a str,
        ) -> Pin<Box<dyn Future<Output = PackageResult<()>> + Send + 'a>> {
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
        ) -> Pin<Box<dyn Future<Output = PackageResult<()>> + Send + 'a>> {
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
        let mut engine = test_engine(home.path(), Arc::new(SystemGit::new()));

        let actions = execute(PackageOperation::List, &mut engine).await;
        assert_eq!(
            actions,
            [EngineAction::Notice("no packages installed".to_owned())]
        );

        let actions = execute(
            PackageOperation::AddLocal {
                path: package.path().to_path_buf(),
                alias: Some("dev".to_owned()),
            },
            &mut engine,
        )
        .await;
        assert!(actions.iter().any(|action| matches!(
            action,
            EngineAction::Notice(text) if text.starts_with("Loaded: dev (")
        )));
        assert!(engine.package_is_loaded("dev"));
        assert_eq!(engine.scripts().len(), 1);

        let actions = execute(PackageOperation::List, &mut engine).await;
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Notice(text)] if text.starts_with("dev local ") && text.contains("(loaded)")
        ));

        let actions = execute(PackageOperation::Info("dev".to_owned()), &mut engine).await;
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
        let actions = execute(PackageOperation::Reload("dev".to_owned()), &mut engine).await;
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Notice(text)] if text.starts_with("Reloaded: dev (")
        ));

        let actions = engine.apply(EngineEvent::Connection(ProtocolEvent::ServerLine(
            ServerLine {
                text: "hello".to_owned(),
                generation: 1,
            },
        )));
        assert!(actions.contains(&EngineAction::ScriptOutput("new".to_owned())));

        let actions = execute(PackageOperation::Remove("dev".to_owned()), &mut engine).await;
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Warning(text)] if text.contains("/reset")
        ));

        let _ = engine.reset_vm().unwrap();
        let actions = execute(PackageOperation::Remove("dev".to_owned()), &mut engine).await;
        assert_eq!(actions, [EngineAction::Notice("Removed: dev".to_owned())]);
        assert!(engine.package_manager().unwrap().aliases().is_empty());
    }

    #[tokio::test]
    async fn load_refuses_when_manifest_script_is_already_loaded_raw() {
        let home = tempfile::tempdir().unwrap();
        let package = local_package("marker = 1");
        let mut engine = test_engine(home.path(), Arc::new(SystemGit::new()));
        let resolved = engine
            .package_manager_mut()
            .unwrap()
            .add_local(package.path(), Some("dev"))
            .unwrap();
        engine
            .load_script_strict(&resolved.scripts[0].path)
            .unwrap();

        let actions = execute(PackageOperation::List, &mut engine).await;
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Notice(text)] if text.starts_with("dev local ") && !text.contains("(loaded)")
        ));

        let actions = execute(PackageOperation::Load("dev".to_owned()), &mut engine).await;
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Error(text)]
                if text.contains("script already loaded") && text.contains("/reset")
        ));
        assert!(!engine.package_is_loaded("dev"));
        assert!(matches!(
            engine.package_state("dev"),
            PackageLoadState::Failed(reason) if reason.contains("script already loaded")
        ));
        assert!(engine.package_manager().unwrap().has_alias("dev"));

        let actions = execute(PackageOperation::List, &mut engine).await;
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Notice(text)] if text.contains("(load failed)")
        ));
        let actions = execute(PackageOperation::Info("dev".to_owned()), &mut engine).await;
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Notice(text)]
                if text.contains("state: load failed: script already loaded:")
        ));

        let actions = execute(PackageOperation::Remove("dev".to_owned()), &mut engine).await;
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Warning(text)] if text.contains("/reset")
        ));
    }

    #[tokio::test]
    async fn load_preserves_loaded_state_on_resolve_failure_and_ignores_missing_alias() {
        let home = tempfile::tempdir().unwrap();
        let package = local_package("marker = 1");
        let mut engine = test_engine(home.path(), Arc::new(SystemGit::new()));
        execute(
            PackageOperation::AddLocal {
                path: package.path().to_path_buf(),
                alias: Some("dev".to_owned()),
            },
            &mut engine,
        )
        .await;
        assert!(engine.package_is_loaded("dev"));
        assert_eq!(engine.scripts().len(), 1);

        std::fs::remove_file(package.path().join("halbarad-package.toml")).unwrap();
        let actions = execute(PackageOperation::Load("dev".to_owned()), &mut engine).await;
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Warning(text)] if text.contains("package already loaded: dev")
        ));
        assert!(engine.package_is_loaded("dev"));
        assert_eq!(engine.scripts().len(), 1);

        let actions = execute(PackageOperation::Load("missing".to_owned()), &mut engine).await;
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Error(text)] if text.contains("package not found")
        ));
        assert_eq!(engine.package_state("missing"), PackageLoadState::NotLoaded);
    }

    #[tokio::test]
    async fn package_load_runs_immediate_callbacks_after_load_notice() {
        let home = tempfile::tempdir().unwrap();
        let package = local_package(r#"connection.on_connect(function() print("hook") end)"#);
        let mut engine = test_engine(home.path(), Arc::new(SystemGit::new()));
        engine.connection_connected();

        let actions = execute(
            PackageOperation::AddLocal {
                path: package.path().to_path_buf(),
                alias: Some("dev".to_owned()),
            },
            &mut engine,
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
        let mut engine = test_engine(home.path(), Arc::new(SystemGit::new()));
        let actions = execute(
            PackageOperation::AddLocal {
                path: package.path().to_path_buf(),
                alias: Some("broken".to_owned()),
            },
            &mut engine,
        )
        .await;
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Error(text)] if text.contains("load failed for broken")
        ));
        assert!(engine.package_manager().unwrap().aliases().is_empty());
        assert!(!engine.package_is_loaded("broken"));
        assert!(engine.scripts().is_empty());
    }

    #[tokio::test]
    async fn prepare_add_does_not_register_until_apply() {
        let home = tempfile::tempdir().unwrap();
        let git = Arc::new(FakeGit::new(COMMIT_A, "print('a')"));
        let mut engine = test_engine(home.path(), git);

        let actions = engine.execute_package_operation(PackageOperation::Add {
            source: "https://example.test/acme/tools".to_owned(),
            alias: Some("tools".to_owned()),
        });
        assert!(actions.is_empty());
        assert!(engine.package_is_busy());
        assert!(engine.package_manager().unwrap().aliases().is_empty());
        assert!(
            PackageManager::open(home.path().to_path_buf(), Arc::new(SystemGit::new()))
                .unwrap()
                .aliases()
                .is_empty()
        );

        let result = engine.wait_package_job().await;
        assert!(engine.package_manager().unwrap().aliases().is_empty());
        let actions = format_outcomes(engine.finish_package_job(result));
        assert!(actions.iter().any(|action| matches!(
            action,
            EngineAction::Notice(text) if text.starts_with("Loaded: tools (")
        )));
        assert!(engine.package_is_loaded("tools"));
        assert_eq!(
            git_commit(
                &PackageManager::open(home.path().to_path_buf(), Arc::new(SystemGit::new()))
                    .unwrap(),
                "tools",
            ),
            COMMIT_A
        );
    }

    #[tokio::test]
    async fn prepared_update_commits_only_on_finish() {
        let home = tempfile::tempdir().unwrap();
        let git = Arc::new(FakeGit::new(COMMIT_A, "print('old')"));
        let mut engine = test_engine(home.path(), git.clone());

        execute(
            PackageOperation::Add {
                source: "https://example.test/acme/tools".to_owned(),
                alias: Some("tools".to_owned()),
            },
            &mut engine,
        )
        .await;
        assert!(engine.package_is_loaded("tools"));

        git.set(COMMIT_B, "print('new')");
        let actions =
            engine.execute_package_operation(PackageOperation::Update(Some("tools".to_owned())));
        assert!(actions.is_empty());
        let result = engine.wait_package_job().await;
        assert_eq!(
            git_commit(engine.package_manager().unwrap(), "tools"),
            COMMIT_A
        );
        assert_eq!(
            git_commit(
                &PackageManager::open(home.path().to_path_buf(), Arc::new(SystemGit::new()))
                    .unwrap(),
                "tools",
            ),
            COMMIT_A
        );

        let actions = format_outcomes(engine.finish_package_job(result));
        assert!(actions.iter().any(|action| matches!(
            action,
            EngineAction::Notice(text) if text.starts_with("Updated: tools (")
        )));
        assert!(actions.iter().any(|action| matches!(
            action,
            EngineAction::Notice(text) if text.starts_with("Commit: ")
        )));
        assert_eq!(
            git_commit(engine.package_manager().unwrap(), "tools"),
            COMMIT_B
        );
        assert!(engine.package_is_loaded("tools"));
        assert_eq!(engine.scripts().len(), 1);
    }

    #[tokio::test]
    async fn update_replaces_loaded_script_and_rolls_back_on_load_failure() {
        let home = tempfile::tempdir().unwrap();
        let git = Arc::new(FakeGit::new(
            COMMIT_A,
            r#"trigger_literal("hello", function() print("old") end)"#,
        ));
        let mut engine = test_engine(home.path(), git.clone());

        let actions = execute(
            PackageOperation::Add {
                source: "https://example.test/acme/tools".to_owned(),
                alias: Some("tools".to_owned()),
            },
            &mut engine,
        )
        .await;
        assert!(actions.iter().any(|action| matches!(
            action,
            EngineAction::Notice(text) if text.starts_with("Loaded: tools (")
        )));
        let old_entry = engine.package_states().loaded("tools").unwrap()[0]
            .path
            .clone();

        git.set(COMMIT_B, "function (");
        let actions = execute(
            PackageOperation::Update(Some("tools".to_owned())),
            &mut engine,
        )
        .await;
        assert!(actions.iter().any(|action| matches!(
            action,
            EngineAction::Error(text) if text.contains("update failed for tools")
        )));
        assert_eq!(
            engine.package_states().loaded("tools").unwrap()[0].path,
            old_entry
        );
        assert_eq!(
            engine
                .package_manager()
                .unwrap()
                .resolve("tools")
                .unwrap()
                .kind,
            PackageKind::Git {
                source: "https://example.test/acme/tools".to_owned(),
                commit: COMMIT_A.to_owned()
            }
        );
        let actions = engine.apply(EngineEvent::Connection(ProtocolEvent::ServerLine(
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
            PackageOperation::Update(Some("tools".to_owned())),
            &mut engine,
        )
        .await;
        assert!(actions.iter().any(|action| matches!(
            action,
            EngineAction::Notice(text) if text.starts_with("Updated: tools (")
        )));
        assert_ne!(
            engine.package_states().loaded("tools").unwrap()[0].path,
            old_entry
        );
        assert_eq!(
            engine
                .package_manager()
                .unwrap()
                .resolve("tools")
                .unwrap()
                .kind,
            PackageKind::Git {
                source: "https://example.test/acme/tools".to_owned(),
                commit: COMMIT_C.to_owned()
            }
        );
        let actions = engine.apply(EngineEvent::Connection(ProtocolEvent::ServerLine(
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
        let mut engine = test_engine(home.path(), Arc::new(SystemGit::new()));
        execute(
            PackageOperation::AddLocal {
                path: package.path().to_path_buf(),
                alias: Some("dev".to_owned()),
            },
            &mut engine,
        )
        .await;
        let actions = execute(PackageOperation::Check(Some("dev".to_owned())), &mut engine).await;
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Warning(text)] if text.contains("local packages do not have remote")
        ));
        let actions = execute(
            PackageOperation::Update(Some("dev".to_owned())),
            &mut engine,
        )
        .await;
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Warning(text)] if text.contains("local packages do not update")
        ));
        assert!(engine.scripts().len() == 1);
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
        let mut engine = test_engine(home.path(), Arc::new(SystemGit::new()));

        let actions = execute(
            PackageOperation::AddLocal {
                path: package.path().to_path_buf(),
                alias: Some("bundle".to_owned()),
            },
            &mut engine,
        )
        .await;
        assert!(actions.iter().any(|action| matches!(
            action,
            EngineAction::Notice(text) if text.starts_with("Loaded: bundle (")
        )));
        assert_eq!(engine.scripts().len(), 2);
        let root = package.path().canonicalize().unwrap();
        assert_eq!(
            engine.loaded_script_paths_in_order(),
            [root.join("main.luau"), root.join("extra.luau"),]
        );
        assert_eq!(
            engine
                .package_states()
                .loaded("bundle")
                .unwrap()
                .iter()
                .map(|script| script.name.as_str())
                .collect::<Vec<_>>(),
            ["main.luau", "extra.luau"]
        );

        let actions = execute(PackageOperation::Info("bundle".to_owned()), &mut engine).await;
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
        let actions = execute(PackageOperation::Reload("bundle".to_owned()), &mut engine).await;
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
        let hello = engine.apply(EngineEvent::Connection(ProtocolEvent::ServerLine(
            ServerLine {
                text: "hello".to_owned(),
                generation: 1,
            },
        )));
        assert!(hello.contains(&EngineAction::ScriptOutput("new-main".to_owned())));
        let world = engine.apply(EngineEvent::Connection(ProtocolEvent::ServerLine(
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
        let actions = execute(PackageOperation::Reload("bundle".to_owned()), &mut engine).await;
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Error(text)] if text.contains("reload failed")
        ));
        let hello = engine.apply(EngineEvent::Connection(ProtocolEvent::ServerLine(
            ServerLine {
                text: "hello".to_owned(),
                generation: 1,
            },
        )));
        assert!(hello.contains(&EngineAction::ScriptOutput("new-main".to_owned())));
        let world = engine.apply(EngineEvent::Connection(ProtocolEvent::ServerLine(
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
        let actions = execute(PackageOperation::Reload("bundle".to_owned()), &mut engine).await;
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
            engine
                .package_states()
                .loaded("bundle")
                .unwrap()
                .iter()
                .map(|script| script.name.as_str())
                .collect::<Vec<_>>(),
            ["main.luau", "third.luau"]
        );
        assert_eq!(
            engine.loaded_script_paths_in_order(),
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
        let mut engine = test_engine(home.path(), Arc::new(SystemGit::new()));

        let actions = execute(
            PackageOperation::AddLocal {
                path: package.path().to_path_buf(),
                alias: Some("broken".to_owned()),
            },
            &mut engine,
        )
        .await;
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Error(text)] if text.contains("load failed for broken")
        ));
        assert!(engine.package_manager().unwrap().aliases().is_empty());
        assert!(!engine.package_is_loaded("broken"));
        assert!(engine.scripts().is_empty());
    }

    #[tokio::test]
    async fn reset_keeps_job_busy_until_cancelled_lock_is_reaped() {
        let home = tempfile::tempdir().unwrap();
        let git = Arc::new(BlockingGit {
            commit: COMMIT_A.to_owned(),
            started: tokio::sync::Notify::new(),
        });
        let mut engine = test_engine(home.path(), git.clone());

        let actions = engine.execute_package_operation(PackageOperation::Add {
            source: "https://example.test/acme/tools".to_owned(),
            alias: None,
        });
        assert!(actions.is_empty());
        tokio::time::timeout(Duration::from_secs(1), git.started.notified())
            .await
            .unwrap();

        engine.reset_vm().unwrap();
        assert!(engine.package_is_busy());
        let actions = format_outcomes(engine.execute_package_operation(PackageOperation::List));
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Error(text)]
                if text.contains("another package operation is in progress")
        ));

        let result = engine.wait_package_job().await;
        let actions = format_outcomes(engine.finish_package_job(result));
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Warning(text)] if text.contains("package operation cancelled")
        ));
        assert!(!engine.package_is_busy());

        let package = local_package("marker = 1");
        let actions = execute(
            PackageOperation::AddLocal {
                path: package.path().to_path_buf(),
                alias: Some("dev".to_owned()),
            },
            &mut engine,
        )
        .await;
        assert!(actions.iter().any(|action| matches!(
            action,
            EngineAction::Notice(text) if text.starts_with("Loaded: dev (")
        )));
    }

    #[tokio::test]
    async fn busy_engine_rejects_commands_and_drop_aborts_job_lock() {
        let home = tempfile::tempdir().unwrap();
        let git = Arc::new(BlockingGit {
            commit: COMMIT_A.to_owned(),
            started: tokio::sync::Notify::new(),
        });
        let mut engine = test_engine(home.path(), git.clone());

        let actions = engine.execute_package_operation(PackageOperation::Add {
            source: "https://example.test/acme/tools".to_owned(),
            alias: None,
        });
        assert!(actions.is_empty());
        tokio::time::timeout(Duration::from_secs(1), git.started.notified())
            .await
            .unwrap();

        let actions = format_outcomes(engine.execute_package_operation(PackageOperation::List));
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Error(text)]
                if text.contains("another package operation is in progress")
        ));

        drop(engine);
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
        assert!(released, "package lock remained held after engine drop");
    }

    #[tokio::test]
    async fn add_local_conflict_names_existing_package_identity() {
        let home = tempfile::tempdir().unwrap();
        let package = local_multi_package(&[("main.luau", "x = 1")]);
        let mut engine = test_engine(home.path(), Arc::new(SystemGit::new()));
        execute(
            PackageOperation::AddLocal {
                path: package.path().to_path_buf(),
                alias: Some("first".to_owned()),
            },
            &mut engine,
        )
        .await;

        let actions = execute(
            PackageOperation::AddLocal {
                path: package.path().to_path_buf(),
                alias: Some("second".to_owned()),
            },
            &mut engine,
        )
        .await;
        let main = package.path().canonicalize().unwrap().join("main.luau");
        let expected = format!("first ({})", main.display());
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Error(text)] if text.contains(&expected)
        ));
        assert!(!engine.package_manager().unwrap().has_alias("second"));
    }
}
