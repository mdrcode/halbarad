use std::collections::BTreeMap;
use std::path::PathBuf;

use halbarad_engine::EngineAction;
use halbarad_package::{PackageKind, PackageManager, ResolvedPackage};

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
    loaded_packages: &mut BTreeMap<String, PathBuf>,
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

fn manifest_script_paths(package: &ResolvedPackage) -> Vec<PathBuf> {
    vec![package.entry.clone()]
}

fn first_loaded_conflict(
    session: &SessionLifecycle,
    package: &ResolvedPackage,
    allowed: &[PathBuf],
) -> Option<PathBuf> {
    let loaded = session.engine().loaded_script_paths_in_order();
    manifest_script_paths(package)
        .into_iter()
        .find(|path| !allowed.contains(path) && loaded.contains(path))
}

fn conflict_message(alias: &str, path: &std::path::Path) -> String {
    format!(
        "cannot load package {alias}: script already loaded: {}; run /reset first",
        path.display()
    )
}

fn list(
    manager: Option<&PackageManager>,
    loaded_packages: &BTreeMap<String, PathBuf>,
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
            Ok(package) => {
                let loaded = loaded_packages.contains_key(&alias);
                list_line(&package, loaded)
            }
            Err(error) => EngineAction::Error(format!("package `{alias}`: {error}")),
        })
        .collect()
}

fn list_line(package: &ResolvedPackage, loaded: bool) -> EngineAction {
    let loaded_suffix = if loaded { " (loaded)" } else { "" };
    match &package.kind {
        PackageKind::Git { source, commit } => EngineAction::Notice(format!(
            "{} installed {} {}{}",
            package.alias,
            short_commit(commit),
            source,
            loaded_suffix
        )),
        PackageKind::Local { path } => EngineAction::Notice(format!(
            "{} local {}{}",
            package.alias,
            path.display(),
            loaded_suffix
        )),
    }
}

fn info(
    manager: Option<&PackageManager>,
    loaded_packages: &BTreeMap<String, PathBuf>,
    alias: &str,
) -> Vec<EngineAction> {
    let Some(manager) = manager else {
        return vec![package_storage_unavailable()];
    };
    let package = match manager.resolve(alias) {
        Ok(package) => package,
        Err(error) => return vec![EngineAction::Error(format!("info failed: {error}"))],
    };
    let loaded = loaded_packages.contains_key(alias);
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
    lines.push(format!("entry: {}", package.manifest.entry));
    lines.push(format!(
        "state: {}",
        if loaded { "loaded" } else { "not loaded" }
    ));
    vec![EngineAction::Notice(lines.join("\n"))]
}

async fn add_git(
    manager: &mut PackageManager,
    session: &mut SessionLifecycle,
    loaded_packages: &mut BTreeMap<String, PathBuf>,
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
    loaded_packages: &mut BTreeMap<String, PathBuf>,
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
    loaded_packages: &mut BTreeMap<String, PathBuf>,
    package: ResolvedPackage,
) -> Vec<EngineAction> {
    let alias = package.alias.clone();
    if let Some(conflict) = first_loaded_conflict(session, &package, &[]) {
        let mut actions = vec![EngineAction::Error(format!(
            "load failed for {alias}: {}",
            conflict_message(&alias, &conflict)
        ))];
        if let Err(rollback_error) = manager.remove(&alias) {
            actions.push(EngineAction::Error(format!(
                "rollback failed for {alias}: {rollback_error}"
            )));
        }
        return actions;
    }
    match session.engine_mut().load_script_strict(&package.entry) {
        Ok(outcome) => {
            loaded_packages.insert(alias.clone(), package.entry);
            let mut actions = outcome.actions;
            actions.push(lifecycle_notice(
                "Loaded",
                &alias,
                outcome.banner.as_deref(),
            ));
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
            actions
        }
    }
}

fn remove(
    manager: &mut PackageManager,
    session: &SessionLifecycle,
    loaded_packages: &mut BTreeMap<String, PathBuf>,
    alias: &str,
) -> Vec<EngineAction> {
    if !session.engine().scripts().is_empty() {
        return vec![EngineAction::Warning(format!(
            "scripts loaded; run /reset before removing {alias}"
        ))];
    }
    match manager.remove(alias) {
        Ok(()) => {
            loaded_packages.remove(alias);
            vec![EngineAction::Notice(format!("Removed: {alias}"))]
        }
        Err(error) => vec![EngineAction::Error(format!("remove failed: {error}"))],
    }
}

fn load(
    manager: &PackageManager,
    session: &mut SessionLifecycle,
    loaded_packages: &mut BTreeMap<String, PathBuf>,
    alias: &str,
) -> Vec<EngineAction> {
    let package = match manager.resolve(alias) {
        Ok(package) => package,
        Err(error) => return vec![EngineAction::Error(format!("load failed: {error}"))],
    };
    if loaded_packages.contains_key(alias) {
        return vec![EngineAction::Warning(format!(
            "package already loaded: {alias}"
        ))];
    }
    if let Some(conflict) = first_loaded_conflict(session, &package, &[]) {
        return vec![EngineAction::Error(format!(
            "load failed: {}",
            conflict_message(alias, &conflict)
        ))];
    }
    match session.engine_mut().load_script_strict(&package.entry) {
        Ok(outcome) => {
            loaded_packages.insert(alias.to_owned(), package.entry);
            let mut actions = outcome.actions;
            actions.push(lifecycle_notice("Loaded", alias, outcome.banner.as_deref()));
            actions
        }
        Err(error) => vec![EngineAction::Error(format!("load failed: {error}"))],
    }
}

fn reload(
    manager: &PackageManager,
    session: &mut SessionLifecycle,
    loaded_packages: &mut BTreeMap<String, PathBuf>,
    alias: &str,
) -> Vec<EngineAction> {
    let package = match manager.resolve(alias) {
        Ok(package) => package,
        Err(error) => return vec![EngineAction::Error(format!("reload failed: {error}"))],
    };
    let Some(old_entry) = loaded_packages.get(alias).cloned() else {
        return vec![EngineAction::Warning(format!(
            "package not loaded: {alias}; run /packages load {alias}"
        ))];
    };
    if let Some(conflict) =
        first_loaded_conflict(session, &package, std::slice::from_ref(&old_entry))
    {
        return vec![EngineAction::Error(format!(
            "reload failed: {}",
            conflict_message(alias, &conflict)
        ))];
    }
    let outcome = if old_entry == package.entry {
        session.engine_mut().reload_script(&package.entry)
    } else {
        session
            .engine_mut()
            .replace_script(&old_entry, &package.entry)
    };
    match outcome {
        Ok(outcome) => {
            loaded_packages.insert(alias.to_owned(), package.entry);
            let mut actions = outcome.actions;
            actions.push(lifecycle_notice(
                "Reloaded",
                alias,
                outcome.banner.as_deref(),
            ));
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
    loaded_packages: &mut BTreeMap<String, PathBuf>,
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
        let outcome = match manager.update(&alias).await {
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
            short_commit(&outcome.old_commit),
            short_commit(&outcome.new_commit)
        );
        if !outcome.changed {
            actions.push(EngineAction::Notice(format!(
                "Up to date: {alias} ({})",
                short_commit(&outcome.new_commit)
            )));
            continue;
        }
        let Some(old_entry) = loaded_packages.get(&alias).cloned() else {
            actions.push(EngineAction::Notice(format!("Updated: {transition}")));
            continue;
        };
        if let Some(conflict) =
            first_loaded_conflict(session, &outcome.package, std::slice::from_ref(&old_entry))
        {
            let mut message = format!(
                "update failed for {alias}: {}",
                conflict_message(&alias, &conflict)
            );
            if let Err(rollback_error) = manager.rollback_git_update(&alias, &outcome.old_commit) {
                message.push_str(&format!("; rollback failed: {rollback_error}"));
            }
            actions.push(EngineAction::Error(message));
            continue;
        }
        let new_entry = outcome.package.entry.clone();
        let reloaded = if old_entry == new_entry {
            session.engine_mut().reload_script(&new_entry)
        } else {
            session.engine_mut().replace_script(&old_entry, &new_entry)
        };
        match reloaded {
            Ok(loaded) => {
                loaded_packages.insert(alias.clone(), new_entry);
                actions.extend(loaded.actions);
                actions.push(lifecycle_notice(
                    "Updated",
                    &transition,
                    loaded.banner.as_deref(),
                ));
            }
            Err(error) => {
                let mut message = format!("update failed for {alias}: {error}");
                if let Err(rollback_error) =
                    manager.rollback_git_update(&alias, &outcome.old_commit)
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
    use std::collections::HashMap;
    use std::future::Future;
    use std::path::{Path, PathBuf};
    use std::pin::Pin;
    use std::sync::{Arc, Mutex};

    use halbarad_engine::{Engine, EngineEvent, TelnetEngine};
    use halbarad_package::{GitBackend, SystemGit, TreeEntry};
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
    const MANIFEST_OID: &str = "1111111111111111111111111111111111111111";
    const MAIN_OID: &str = "2222222222222222222222222222222222222222";

    struct FakeGit {
        commit: Mutex<String>,
        blobs: Mutex<HashMap<String, Vec<u8>>>,
    }

    impl FakeGit {
        fn new(commit: &str, main: &str) -> Self {
            let mut blobs = HashMap::new();
            blobs.insert(
                MANIFEST_OID.to_owned(),
                b"schema = 1\nentry = \"main.luau\"\n".to_vec(),
            );
            blobs.insert(MAIN_OID.to_owned(), main.as_bytes().to_vec());
            Self {
                commit: Mutex::new(commit.to_owned()),
                blobs: Mutex::new(blobs),
            }
        }

        fn set(&self, commit: &str, main: &str) {
            *self.commit.lock().unwrap() = commit.to_owned();
            self.blobs
                .lock()
                .unwrap()
                .insert(MAIN_OID.to_owned(), main.as_bytes().to_vec());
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

        fn list_tree<'a>(
            &'a self,
            _mirror: &'a Path,
            _commit: &'a str,
        ) -> Pin<Box<dyn Future<Output = halbarad_package::Result<Vec<TreeEntry>>> + Send + 'a>>
        {
            Box::pin(async {
                Ok(vec![
                    TreeEntry {
                        path: "halbarad-package.toml".to_owned(),
                        mode: "100644".to_owned(),
                        oid: MANIFEST_OID.to_owned(),
                    },
                    TreeEntry {
                        path: "main.luau".to_owned(),
                        mode: "100644".to_owned(),
                        oid: MAIN_OID.to_owned(),
                    },
                ])
            })
        }

        fn read_blob<'a>(
            &'a self,
            _mirror: &'a Path,
            oid: &'a str,
        ) -> Pin<Box<dyn Future<Output = halbarad_package::Result<Vec<u8>>> + Send + 'a>> {
            Box::pin(async move {
                self.blobs
                    .lock()
                    .unwrap()
                    .get(oid)
                    .cloned()
                    .ok_or_else(|| std::io::Error::other("missing fake blob").into())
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
        let mut loaded = BTreeMap::new();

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
            EngineAction::Notice(text) if text == "Loaded: dev"
        )));
        assert!(loaded.contains_key("dev"));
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
                    && text.contains("entry: main.luau")
                    && text.contains("state: loaded")
        ));

        let (command, args) = Command::parse_for(CommandOwner::App, "/scripts").unwrap();
        assert_eq!(command, Command::Scripts);
        let actions = script_commands::handle(&mut session, command, args, &loaded);
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Notice(text)] if text.contains("package=dev")
        ));

        let entry = loaded.get("dev").unwrap().clone();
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
            [EngineAction::Notice(text)] if text == "Reloaded: dev"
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
        loaded.clear();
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
            .load_script_strict(&resolved.entry)
            .unwrap();
        let mut loaded = BTreeMap::new();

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
        assert!(loaded.is_empty());
        assert!(manager.as_ref().unwrap().has_alias("dev"));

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
        let mut loaded = BTreeMap::new();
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
        assert!(loaded.is_empty());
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
        let mut loaded = BTreeMap::new();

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
            EngineAction::Notice(text) if text == "Loaded: tools"
        )));
        let old_entry = loaded.get("tools").unwrap().clone();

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
        assert_eq!(loaded.get("tools"), Some(&old_entry));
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
        assert_ne!(loaded.get("tools"), Some(&old_entry));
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
        let mut loaded = BTreeMap::new();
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
}
