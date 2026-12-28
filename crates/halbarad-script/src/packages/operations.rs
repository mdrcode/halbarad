use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::Context;
use halbarad_package::{
    PackageKind, PackageManager, PreparedUpdate, ResolvedPackage, UpdateOutcome,
};

use super::state::{
    LoadedScript, PackageLoadState, PackageLoadStates, package_identity, script_identity,
};
use super::{
    PackageApplyResult, PackageHint, PackageOperation, PackageOutcome, PackageRollbackInput,
    lifecycle_notice,
};
use crate::engine::map_action;
use crate::host::ScriptHost;
use crate::host::changes::HostScriptChangeOutcome;
use crate::outcome::ScriptChange;

const PACKAGE_PREPARATION_TIMEOUT: Duration = Duration::from_secs(60);

pub(crate) enum PackagePreparationPlan {
    Operation(PackageOperation),
    RemoveBlocked { alias: String },
    LoadAlreadyLoaded { alias: String },
}

pub(crate) enum PackageRollbackRequest {
    RemoveAlias { alias: String },
    RestoreGitCommit { alias: String, old_commit: String },
}

pub(crate) struct PackageRollback {
    pub(crate) manager: Option<PackageManager>,
    pub(crate) requests: Vec<PackageRollbackRequest>,
}

pub(crate) struct RollbackPreparation {
    manager: Option<PackageManager>,
    outcomes: Vec<PackageOutcome>,
}

pub(crate) enum PackageListEntry {
    Resolved(ResolvedPackage),
    Error { alias: String, message: String },
}

pub(crate) struct PreparedPackage {
    pub(crate) package: ResolvedPackage,
    pub(crate) sources: Result<BTreeMap<PathBuf, String>, String>,
}

impl PreparedPackage {
    pub(crate) fn prepare(package: ResolvedPackage) -> Self {
        Self {
            sources: read_package_sources(&package),
            package,
        }
    }
}

pub(crate) enum PreparedPackageLoad {
    Failed {
        alias: String,
        reason: String,
    },
    Resolved {
        alias: String,
        prepared: PreparedPackage,
    },
}

pub(crate) fn prepare_all_packages(manager: Option<&PackageManager>) -> Vec<PreparedPackageLoad> {
    let Some(manager) = manager else {
        return Vec::new();
    };
    manager
        .resolve_all()
        .into_iter()
        .map(|(alias, result)| match result {
            Ok(package) => PreparedPackageLoad::Resolved {
                alias,
                prepared: PreparedPackage::prepare(package),
            },
            Err(error) => PreparedPackageLoad::Failed {
                alias,
                reason: error.to_string(),
            },
        })
        .collect()
}

fn read_package_sources(package: &ResolvedPackage) -> Result<BTreeMap<PathBuf, String>, String> {
    let mut sources = BTreeMap::new();
    for script in &package.scripts {
        let source = fs::read_to_string(&script.path)
            .with_context(|| format!("read script {}", script.path.display()))
            .map_err(|error| format!("{error:#}"))?;
        sources.insert(script.path.clone(), source);
    }
    Ok(sources)
}

pub(crate) enum PackagePreparation {
    Actions(Vec<PackageOutcome>),
    List(Vec<PackageListEntry>),
    Info(ResolvedPackage),
    Add {
        manager: PackageManager,
        prepared: PreparedPackage,
    },
    Remove {
        alias: String,
        manager: PackageManager,
    },
    Load {
        alias: String,
        resolved: Result<PreparedPackage, String>,
        has_alias: bool,
    },
    Reload {
        alias: String,
        resolved: Result<PreparedPackage, String>,
    },
    Update {
        manager: PackageManager,
        items: Vec<PreparedUpdateItem>,
    },
}

pub(crate) enum PreparedUpdateItem {
    Action(PackageOutcome),
    Outcome {
        outcome: UpdateOutcome,
        sources: Result<BTreeMap<PathBuf, String>, String>,
    },
}

pub(crate) fn preparation_input(
    operation: PackageOperation,
    manager: Option<PackageManager>,
    session: &ScriptHost,
    loaded_packages: &PackageLoadStates,
) -> super::PackagePreparationInput {
    let plan = match &operation {
        PackageOperation::Remove(alias) if manager.is_some() && !session.scripts().is_empty() => {
            PackagePreparationPlan::RemoveBlocked {
                alias: alias.clone(),
            }
        }
        PackageOperation::Load(alias) if manager.is_some() && loaded_packages.is_loaded(alias) => {
            PackagePreparationPlan::LoadAlreadyLoaded {
                alias: alias.clone(),
            }
        }
        _ => PackagePreparationPlan::Operation(operation),
    };
    super::PackagePreparationInput::new(plan, manager)
}

pub(crate) async fn prepare(
    plan: PackagePreparationPlan,
    manager: Option<PackageManager>,
) -> PackagePreparation {
    prepare_with_timeout(plan, manager, PACKAGE_PREPARATION_TIMEOUT).await
}

async fn prepare_with_timeout(
    plan: PackagePreparationPlan,
    manager: Option<PackageManager>,
    timeout: Duration,
) -> PackagePreparation {
    match tokio::time::timeout(timeout, prepare_inner(plan, manager)).await {
        Ok(prepared) => prepared,
        Err(_) => PackagePreparation::Actions(vec![PackageOutcome::error(format!(
            "package operation timed out after {timeout:?}"
        ))]),
    }
}

async fn prepare_inner(
    plan: PackagePreparationPlan,
    manager: Option<PackageManager>,
) -> PackagePreparation {
    match plan {
        PackagePreparationPlan::RemoveBlocked { alias } => {
            PackagePreparation::Actions(vec![PackageOutcome::warning_with_hint(
                "scripts loaded",
                Some(PackageHint::ResetVmBeforeRemove { alias }),
            )])
        }
        PackagePreparationPlan::LoadAlreadyLoaded { alias } => {
            PackagePreparation::Actions(vec![PackageOutcome::warning(format!(
                "package already loaded: {alias}"
            ))])
        }
        PackagePreparationPlan::Operation(request) => prepare_operation(request, manager).await,
    }
}

async fn prepare_operation(
    request: PackageOperation,
    manager: Option<PackageManager>,
) -> PackagePreparation {
    let Some(mut manager) = manager else {
        return PackagePreparation::Actions(vec![match request {
            PackageOperation::List => PackageOutcome::notice("no packages installed"),
            _ => package_storage_unavailable(),
        }]);
    };
    match request {
        PackageOperation::List => {
            let entries = manager
                .resolve_all()
                .into_iter()
                .map(|(alias, result)| match result {
                    Ok(package) => PackageListEntry::Resolved(package),
                    Err(error) => PackageListEntry::Error {
                        alias,
                        message: error.to_string(),
                    },
                })
                .collect::<Vec<_>>();
            if entries.is_empty() {
                PackagePreparation::Actions(vec![PackageOutcome::notice("no packages installed")])
            } else {
                PackagePreparation::List(entries)
            }
        }
        PackageOperation::Info(alias) => match manager.resolve(&alias) {
            Ok(package) => PackagePreparation::Info(package),
            Err(error) => PackagePreparation::Actions(vec![PackageOutcome::error(format!(
                "info failed: {error}"
            ))]),
        },
        PackageOperation::Remove(alias) => match manager.remove(&alias) {
            Ok(()) => PackagePreparation::Remove { alias, manager },
            Err(error) => PackagePreparation::Actions(vec![PackageOutcome::error(format!(
                "remove failed: {error}"
            ))]),
        },
        PackageOperation::Load(alias) => {
            let resolved = manager
                .resolve(&alias)
                .map(PreparedPackage::prepare)
                .map_err(|error| error.to_string());
            let has_alias = resolved.is_ok() || manager.has_alias(&alias);
            PackagePreparation::Load {
                alias,
                resolved,
                has_alias,
            }
        }
        PackageOperation::Reload(alias) => {
            let resolved = manager
                .resolve(&alias)
                .map(PreparedPackage::prepare)
                .map_err(|error| error.to_string());
            PackagePreparation::Reload { alias, resolved }
        }
        PackageOperation::Add { source, alias } => {
            match manager.prepare_add_git(&source, alias.as_deref()).await {
                Ok(prepared) => match manager.commit_add_git(prepared) {
                    Ok(package) => PackagePreparation::Add {
                        manager,
                        prepared: PreparedPackage::prepare(package),
                    },
                    Err(error) => PackagePreparation::Actions(vec![PackageOutcome::error(
                        format!("add failed: {error}"),
                    )]),
                },
                Err(error) => PackagePreparation::Actions(vec![PackageOutcome::error_with_hint(
                    format!("add failed: {error}"),
                    Some(PackageHint::AddLocalFallback),
                )]),
            }
        }
        PackageOperation::AddLocal { path, alias } => {
            match manager.prepare_add_local(&path, alias.as_deref()) {
                Ok(prepared) => match manager.commit_add_local(prepared) {
                    Ok(package) => PackagePreparation::Add {
                        manager,
                        prepared: PreparedPackage::prepare(package),
                    },
                    Err(error) => PackagePreparation::Actions(vec![PackageOutcome::error(
                        format!("add-local failed: {error}"),
                    )]),
                },
                Err(error) => PackagePreparation::Actions(vec![PackageOutcome::error(format!(
                    "add-local failed: {error}"
                ))]),
            }
        }
        PackageOperation::Check(alias) => {
            PackagePreparation::Actions(check(&manager, alias.as_deref()).await)
        }
        PackageOperation::Update(target) => prepare_update_command(manager, target).await,
    }
}

pub(crate) fn apply(
    prepared: PackagePreparation,
    manager: &mut Option<PackageManager>,
    session: &mut ScriptHost,
    loaded_packages: &mut PackageLoadStates,
) -> PackageApplyResult {
    let mut rollback_requests = Vec::new();
    let outcomes = match prepared {
        PackagePreparation::Actions(actions) => actions,
        PackagePreparation::List(entries) => apply_list(entries, loaded_packages),
        PackagePreparation::Info(package) => apply_info(&package, loaded_packages),
        PackagePreparation::Add {
            manager: new_manager,
            prepared,
        } => {
            *manager = Some(new_manager);
            finish_add(session, loaded_packages, prepared, &mut rollback_requests)
        }
        PackagePreparation::Remove {
            alias,
            manager: new_manager,
        } => {
            *manager = Some(new_manager);
            loaded_packages.clear(&alias);
            vec![PackageOutcome::notice(format!("Removed: {alias}"))]
        }
        PackagePreparation::Load {
            alias,
            resolved,
            has_alias,
        } => apply_load(&alias, resolved, has_alias, session, loaded_packages),
        PackagePreparation::Reload { alias, resolved } => {
            apply_reload(&alias, resolved, session, loaded_packages)
        }
        PackagePreparation::Update {
            manager: new_manager,
            items,
        } => {
            *manager = Some(new_manager);
            apply_update_items(session, loaded_packages, items, &mut rollback_requests)
        }
    };
    let rollback = if rollback_requests.is_empty() {
        None
    } else {
        Some(PackageRollbackInput::new(
            manager.clone(),
            rollback_requests,
        ))
    };
    PackageApplyResult::new(outcomes, rollback)
}

pub(crate) async fn prepare_rollback(rollback: PackageRollback) -> RollbackPreparation {
    prepare_rollback_with_timeout(rollback, PACKAGE_PREPARATION_TIMEOUT).await
}

async fn prepare_rollback_with_timeout(
    rollback: PackageRollback,
    timeout: Duration,
) -> RollbackPreparation {
    let PackageRollback {
        mut manager,
        requests,
    } = rollback;
    let mut outcomes = Vec::new();
    let result = tokio::time::timeout(
        timeout,
        rollback_inner(&mut manager, &requests, &mut outcomes),
    )
    .await;
    if result.is_err() {
        outcomes.push(PackageOutcome::error(format!(
            "package rollback timed out after {timeout:?}"
        )));
    }
    RollbackPreparation { manager, outcomes }
}

async fn rollback_inner(
    manager: &mut Option<PackageManager>,
    requests: &[PackageRollbackRequest],
    outcomes: &mut Vec<PackageOutcome>,
) {
    for request in requests {
        tokio::task::yield_now().await;
        let Some(manager) = manager.as_mut() else {
            outcomes.push(PackageOutcome::error(
                "rollback failed: package storage is not configured",
            ));
            continue;
        };
        match request {
            PackageRollbackRequest::RemoveAlias { alias } => {
                if let Err(error) = manager.remove(alias) {
                    outcomes.push(PackageOutcome::error(format!(
                        "rollback failed for {alias}: {error}"
                    )));
                }
            }
            PackageRollbackRequest::RestoreGitCommit { alias, old_commit } => {
                if let Err(error) = manager.rollback_git_update(alias, old_commit) {
                    outcomes.push(PackageOutcome::error(format!(
                        "rollback failed for {alias}: {error}"
                    )));
                }
            }
        }
    }
}

pub(crate) fn apply_rollback(
    prepared: RollbackPreparation,
    manager: &mut Option<PackageManager>,
) -> Vec<PackageOutcome> {
    if let Some(prepared_manager) = prepared.manager {
        *manager = Some(prepared_manager);
    }
    prepared.outcomes
}

fn package_storage_unavailable() -> PackageOutcome {
    PackageOutcome::error("package storage is not configured")
}

pub(crate) fn load_all(
    manager: Option<&PackageManager>,
    loaded_packages: &mut PackageLoadStates,
    session: &mut ScriptHost,
) -> Vec<PackageOutcome> {
    let items = prepare_all_packages(manager);
    load_all_prepared(items, loaded_packages, session)
}

pub(crate) fn load_all_prepared(
    items: Vec<PreparedPackageLoad>,
    loaded_packages: &mut PackageLoadStates,
    session: &mut ScriptHost,
) -> Vec<PackageOutcome> {
    loaded_packages.clear_all();
    let mut actions = Vec::new();
    for item in items {
        let (alias, package, sources) = match item {
            PreparedPackageLoad::Failed { alias, reason } => {
                loaded_packages.mark_failed(alias.clone(), reason.clone());
                actions.push(PackageOutcome::error(format!(
                    "package {alias} failed: {reason}"
                )));
                continue;
            }
            PreparedPackageLoad::Resolved { alias, prepared } => {
                let PreparedPackage { package, sources } = prepared;
                (alias, package, sources)
            }
        };
        match apply_package_script_set(
            &alias,
            "Loaded",
            &package,
            Some(&sources),
            &[],
            session,
            loaded_packages,
        ) {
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
    sources: Option<&BTreeMap<PathBuf, String>>,
    session: &mut ScriptHost,
    loaded_packages: &mut PackageLoadStates,
) -> Result<Vec<PackageOutcome>, PackageApplyError> {
    let outcome = match sources {
        Some(sources) => session.apply_prepared_script_changes(&changes, sources),
        None => session.apply_script_changes(&changes),
    }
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
    sources: Option<&Result<BTreeMap<PathBuf, String>, String>>,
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
    let sources = match sources {
        Some(Ok(sources)) => Some(sources),
        Some(Err(error)) => return Err(PackageApplyError::Apply(error.clone())),
        None => None,
    };
    apply_package_changes(
        alias,
        verb,
        package,
        build_script_changes(old_scripts, package),
        sources,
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

fn apply_list(
    entries: Vec<PackageListEntry>,
    loaded_packages: &PackageLoadStates,
) -> Vec<PackageOutcome> {
    entries
        .into_iter()
        .map(|entry| match entry {
            PackageListEntry::Resolved(package) => {
                list_line(&package, loaded_packages.state(&package.alias))
            }
            PackageListEntry::Error { alias, message } => {
                PackageOutcome::error(format!("package `{alias}`: {message}"))
            }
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

fn apply_info(
    package: &ResolvedPackage,
    loaded_packages: &PackageLoadStates,
) -> Vec<PackageOutcome> {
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
    let state = match loaded_packages.state(&package.alias) {
        PackageLoadState::NotLoaded => "not loaded".to_owned(),
        PackageLoadState::Loaded(_) => "loaded".to_owned(),
        PackageLoadState::Failed(reason) => format!("load failed: {reason}"),
    };
    lines.push(format!("state: {state}"));
    vec![PackageOutcome::notice(lines.join("\n"))]
}

fn finish_add(
    session: &mut ScriptHost,
    loaded_packages: &mut PackageLoadStates,
    prepared: PreparedPackage,
    rollback_requests: &mut Vec<PackageRollbackRequest>,
) -> Vec<PackageOutcome> {
    let PreparedPackage { package, sources } = prepared;
    let alias = package.alias.clone();
    let actions = match apply_package_script_set(
        &alias,
        "Loaded",
        &package,
        Some(&sources),
        &[],
        session,
        loaded_packages,
    ) {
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
    loaded_packages.clear(&alias);
    rollback_requests.push(PackageRollbackRequest::RemoveAlias { alias });
    actions
}

fn apply_load(
    alias: &str,
    resolved: Result<PreparedPackage, String>,
    has_alias: bool,
    session: &mut ScriptHost,
    loaded_packages: &mut PackageLoadStates,
) -> Vec<PackageOutcome> {
    let PreparedPackage { package, sources } = match resolved {
        Ok(prepared) => prepared,
        Err(reason) => {
            if has_alias {
                loaded_packages.mark_failed(alias.to_owned(), reason.clone());
            }
            return vec![PackageOutcome::error(format!("load failed: {reason}"))];
        }
    };
    match apply_package_script_set(
        alias,
        "Loaded",
        &package,
        Some(&sources),
        &[],
        session,
        loaded_packages,
    ) {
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

fn apply_reload(
    alias: &str,
    resolved: Result<PreparedPackage, String>,
    session: &mut ScriptHost,
    loaded_packages: &mut PackageLoadStates,
) -> Vec<PackageOutcome> {
    let PreparedPackage { package, sources } = match resolved {
        Ok(prepared) => prepared,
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
        Some(&sources),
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

enum PendingUpdateItem {
    Action(PackageOutcome),
    Prepared(PreparedUpdate),
}

async fn prepare_update_command(
    mut manager: PackageManager,
    target: Option<String>,
) -> PackagePreparation {
    let targets = match selected_package_aliases(&manager, target) {
        Ok(targets) => targets,
        Err(action) => return PackagePreparation::Actions(vec![action]),
    };
    if targets.is_empty() {
        return PackagePreparation::Actions(vec![PackageOutcome::notice("no packages to update")]);
    }
    let mut drafts = Vec::new();
    for alias in targets {
        if manager.is_local(&alias) {
            drafts.push(PendingUpdateItem::Action(PackageOutcome::warning(format!(
                "local packages do not update from a remote: {alias}"
            ))));
            continue;
        }
        match manager.prepare_update(&alias).await {
            Ok(prepared) => drafts.push(PendingUpdateItem::Prepared(prepared)),
            Err(error) => drafts.push(PendingUpdateItem::Action(PackageOutcome::error(format!(
                "update failed for {alias}: {error}"
            )))),
        }
    }
    let mut items = Vec::with_capacity(drafts.len());
    for draft in drafts {
        match draft {
            PendingUpdateItem::Action(action) => items.push(PreparedUpdateItem::Action(action)),
            PendingUpdateItem::Prepared(prepared) => {
                let alias = prepared.alias().to_owned();
                match manager.commit_update(prepared) {
                    Ok(outcome) => {
                        let sources = if outcome.changed {
                            read_package_sources(&outcome.package)
                        } else {
                            Ok(BTreeMap::new())
                        };
                        items.push(PreparedUpdateItem::Outcome { outcome, sources });
                    }
                    Err(error) => items.push(PreparedUpdateItem::Action(PackageOutcome::error(
                        format!("update failed for {alias}: {error}"),
                    ))),
                }
            }
        }
    }
    PackagePreparation::Update { manager, items }
}

fn apply_update_items(
    session: &mut ScriptHost,
    loaded_packages: &mut PackageLoadStates,
    items: Vec<PreparedUpdateItem>,
    rollback_requests: &mut Vec<PackageRollbackRequest>,
) -> Vec<PackageOutcome> {
    let mut actions = Vec::new();
    for item in items {
        match item {
            PreparedUpdateItem::Action(action) => actions.push(action),
            PreparedUpdateItem::Outcome { outcome, sources } => apply_update_outcome(
                session,
                loaded_packages,
                outcome,
                &sources,
                &mut actions,
                rollback_requests,
            ),
        }
    }
    actions
}

fn apply_update_outcome(
    session: &mut ScriptHost,
    loaded_packages: &mut PackageLoadStates,
    update_outcome: UpdateOutcome,
    sources: &Result<BTreeMap<PathBuf, String>, String>,
    actions: &mut Vec<PackageOutcome>,
    rollback_requests: &mut Vec<PackageRollbackRequest>,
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
        Some(sources),
        &old_scripts,
        session,
        loaded_packages,
    ) {
        Ok(mut applied) => {
            actions.append(&mut applied);
            actions.push(PackageOutcome::notice(format!("Commit: {transition}")));
        }
        Err(PackageApplyError::Conflict(conflict)) => {
            actions.push(PackageOutcome::error_with_hint(
                format!(
                    "update failed for {alias}: {}",
                    conflict_message(&alias, &conflict, loaded_packages)
                ),
                Some(PackageHint::ResetVm),
            ));
            rollback_requests.push(PackageRollbackRequest::RestoreGitCommit {
                alias,
                old_commit: update_outcome.old_commit,
            });
        }
        Err(PackageApplyError::Apply(error)) => {
            actions.push(PackageOutcome::error(format!(
                "update failed for {alias}: {error}"
            )));
            rollback_requests.push(PackageRollbackRequest::RestoreGitCommit {
                alias,
                old_commit: update_outcome.old_commit,
            });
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

    use crate::{PackageLoadState, PackageOperation, PreparedPackageOperation, ScriptedEngine};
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
        let prepared = engine.package_preparation_input(request).prepare().await;
        let (mut outcomes, rollback) = engine.apply_package_preparation(prepared).into_parts();
        if let Some(rollback) = rollback {
            let prepared = rollback.prepare().await;
            outcomes.extend(engine.apply_package_rollback(prepared));
        }
        format_outcomes(outcomes)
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
    async fn prepare_add_commits_storage_before_apply() {
        let home = tempfile::tempdir().unwrap();
        let git = Arc::new(FakeGit::new(COMMIT_A, "print('a')"));
        let mut engine = test_engine(home.path(), git);

        let prepared = engine
            .package_preparation_input(PackageOperation::Add {
                source: "https://example.test/acme/tools".to_owned(),
                alias: Some("tools".to_owned()),
            })
            .prepare()
            .await;
        assert!(engine.package_manager().unwrap().aliases().is_empty());
        assert!(
            PackageManager::open(home.path().to_path_buf(), Arc::new(SystemGit::new()))
                .unwrap()
                .has_alias("tools")
        );
        assert!(!engine.package_is_loaded("tools"));

        let (outcomes, rollback) = engine.apply_package_preparation(prepared).into_parts();
        assert!(rollback.is_none());
        let actions = format_outcomes(outcomes);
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
    async fn prepare_update_commits_storage_before_apply() {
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
        let prepared = engine
            .package_preparation_input(PackageOperation::Update(Some("tools".to_owned())))
            .prepare()
            .await;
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
            COMMIT_B
        );

        let (outcomes, rollback) = engine.apply_package_preparation(prepared).into_parts();
        assert!(rollback.is_none());
        let actions = format_outcomes(outcomes);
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
    async fn prepare_times_out_hanging_git_operation() {
        let home = tempfile::tempdir().unwrap();
        let git = Arc::new(BlockingGit {
            commit: COMMIT_A.to_owned(),
            started: tokio::sync::Notify::new(),
        });
        let mut engine = test_engine(home.path(), git);

        let manager = engine.package_manager().unwrap().clone();
        let prepared = prepare_with_timeout(
            PackagePreparationPlan::Operation(PackageOperation::Add {
                source: "https://example.test/acme/tools".to_owned(),
                alias: Some("tools".to_owned()),
            }),
            Some(manager),
            Duration::from_millis(50),
        )
        .await;
        let (outcomes, rollback) = engine
            .apply_package_preparation(PreparedPackageOperation::new(prepared))
            .into_parts();
        assert!(rollback.is_none());
        let actions = format_outcomes(outcomes);
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Error(text)] if text.contains("package operation timed out")
        ));
        assert!(engine.package_manager().unwrap().aliases().is_empty());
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
