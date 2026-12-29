use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use halbarad_package::{
    GitBackend, PackageKind, PackageManager, SystemGit, normalize_https_source, parse_manifest,
    read_manifest, validate_alias,
};

const COMMIT_A: &str = "0123456789abcdef0123456789abcdef01234567";
const COMMIT_B: &str = "fedcba9876543210fedcba9876543210fedcba98";

// Advisory file locks are inherited by forked children until exec (even with
// CLOEXEC). Serialize tests that hold package locks with the test that spawns
// Git children so a concurrent fork cannot transiently retain a dropped lock.
static FORK_SENSITIVE_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct FakeGit {
    remote: Mutex<String>,
    files: Mutex<HashMap<String, Vec<u8>>>,
}

impl FakeGit {
    fn new(commit: &str, files: &[(&str, &[u8])]) -> Self {
        let files = files
            .iter()
            .map(|(path, data)| ((*path).to_owned(), data.to_vec()))
            .collect();
        Self {
            remote: Mutex::new(commit.to_owned()),
            files: Mutex::new(files),
        }
    }

    fn set_remote(&self, commit: &str, files: &[(&str, &[u8])]) {
        let replacement = Self::new(commit, files);
        *self.remote.lock().unwrap() = replacement.remote.lock().unwrap().clone();
        *self.files.lock().unwrap() = replacement.files.lock().unwrap().clone();
    }
}

impl GitBackend for FakeGit {
    fn ls_remote_default_commit<'a>(
        &'a self,
        _source: &'a str,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = halbarad_package::Result<String>> + Send + 'a>,
    > {
        Box::pin(async move { Ok(self.remote.lock().unwrap().clone()) })
    }

    fn fetch_commit<'a>(
        &'a self,
        _source: &'a str,
        _mirror: &'a Path,
        _commit: &'a str,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = halbarad_package::Result<()>> + Send + 'a>,
    > {
        Box::pin(async { Ok(()) })
    }

    fn checkout_commit<'a>(
        &'a self,
        _mirror: &'a Path,
        _commit: &'a str,
        destination: &'a Path,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = halbarad_package::Result<()>> + Send + 'a>,
    > {
        Box::pin(async move {
            let files = self.files.lock().unwrap().clone();
            for (path, data) in files {
                let path = destination.join(path);
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::write(&path, data)?;
            }
            Ok(())
        })
    }
}

fn git_files(main: &[u8]) -> Vec<(&'static str, &[u8])> {
    vec![
        (
            "halbarad-package.toml",
            br#"schema = 1
scripts = ["main.luau"]
"# as &[u8],
        ),
        ("main.luau", main),
    ]
}

fn git_commit(manager: &PackageManager, alias: &str) -> String {
    manager
        .git_commit(alias)
        .unwrap_or_else(|| panic!("expected git package: {alias}"))
        .to_owned()
}

#[test]
fn source_and_alias_validation() {
    assert_eq!(
        normalize_https_source("https://GitHub.com/acme/mume-tools.git/").unwrap(),
        "https://github.com/acme/mume-tools"
    );
    for bad in [
        "http://example.test/a/b",
        "ssh://git@example.test/a/b",
        "https://user:pass@example.test/a/b",
        "https://example.test/a/b?ref=main",
        "https://example.test/a/b#frag",
        "https://example.test/",
    ] {
        assert!(normalize_https_source(bad).is_err(), "{bad}");
    }
    assert!(validate_alias("acme/mume-tools").is_ok());
    assert!(validate_alias("Ax").is_ok());
    for bad in ["", "a b", "-a", "../a", "a//b", ".a"] {
        assert!(validate_alias(bad).is_err(), "{bad}");
    }
}

#[test]
fn manifest_is_strict_and_contains_scripts() {
    assert_eq!(
        parse_manifest("schema = 1\nscripts = [\"main.luau\"]\n")
            .unwrap()
            .scripts,
        ["main.luau"]
    );
    assert_eq!(
        parse_manifest("schema = 1\nscripts = [\"main.luau\", \"ui.luau\"]\n")
            .unwrap()
            .scripts,
        ["main.luau", "ui.luau"]
    );
    assert!(
        parse_manifest("schema = 1\nscripts = [\"main.luau\"]\nversion = \"1.0.0\"\n").is_err()
    );
    assert!(parse_manifest("schema = 2\nscripts = [\"main.luau\"]\n").is_err());
    assert!(parse_manifest("schema = 1\nentry = \"main.luau\"\n").is_err());
    assert!(parse_manifest("schema = 1\nscripts = []\n").is_err());
    assert!(parse_manifest("schema = 1\nscripts = [\"main.luau\", \"main.luau\"]\n").is_err());
    assert!(parse_manifest("schema = 1\nscripts = [\"../main.luau\"]\n").is_err());

    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("halbarad-package.toml"),
        "schema = 1\nscripts = [\"main.luau\", \"ui.luau\"]\n",
    )
    .unwrap();
    assert!(read_manifest(dir.path()).is_err());
    std::fs::write(dir.path().join("main.luau"), "x = 1").unwrap();
    assert!(read_manifest(dir.path()).is_err());
    std::fs::write(dir.path().join("ui.luau"), "y = 2").unwrap();
    let (_, scripts) = read_manifest(dir.path()).unwrap();
    let root = dir.path().canonicalize().unwrap();
    assert_eq!(scripts.len(), 2);
    assert_eq!(scripts[0].name, "main.luau");
    assert_eq!(scripts[0].path, root.join("main.luau"));
    assert_eq!(scripts[1].name, "ui.luau");
    assert_eq!(scripts[1].path, root.join("ui.luau"));
}

#[test]
fn manifest_parses_gmcp_and_shell_settings_and_rejects_endpoint() {
    let manifest = parse_manifest(
        r#"
            schema = 1
            scripts = ["main.luau"]

            [gmcp]
            modules = ["Core 1", "Room 2"]

            [shell]
            banner = "Package ${endpoint}"
            transcript_lines = 42

            [shell.dock.content3]
            left = "${mume_char_status}"
        "#,
    )
    .unwrap();
    assert_eq!(
        manifest.gmcp_modules.as_deref(),
        Some(["Core 1".to_owned(), "Room 2".to_owned()].as_slice())
    );
    let mut runtime = halbarad_config::RuntimeConfig::default();
    manifest.apply_to_runtime(&mut runtime).unwrap();
    let shell = runtime.shell();
    assert_eq!(shell.banner, "Package ${endpoint}");
    assert_eq!(shell.transcript_lines, 42);
    assert_eq!(shell.dock.rows[2].left, "${mume_char_status}");
    assert_eq!(shell.dock.rows[1].fill, "─");
    assert_eq!(
        runtime.gmcp_modules(),
        Some(["Core 1".to_owned(), "Room 2".to_owned()].as_slice())
    );

    assert!(
        parse_manifest("schema = 1\nscripts = [\"main.luau\"]\nendpoint = \"host:1\"\n").is_err()
    );
    assert!(
        parse_manifest(
            "schema = 1\nscripts = [\"main.luau\"]\n[shell]\nunknown_shell_key = true\n"
        )
        .is_err()
    );
    assert!(
        parse_manifest(
            "schema = 1\nscripts = [\"main.luau\"]\n[shell]\ncompound_delimiter = \"::\"\n"
        )
        .is_err()
    );
    assert!(
        parse_manifest("schema = 1\nscripts = [\"main.luau\"]\n[gmcp]\nunknown_gmcp_key = []\n")
            .is_err()
    );
}

#[cfg(unix)]
#[test]
fn manifest_rejects_duplicate_canonical_script_paths() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("halbarad-package.toml"),
        "schema = 1\nscripts = [\"main.luau\", \"link.luau\"]\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("main.luau"), "x = 1").unwrap();
    std::os::unix::fs::symlink("main.luau", dir.path().join("link.luau")).unwrap();
    let error = read_manifest(dir.path()).unwrap_err().to_string();
    assert!(error.contains("same file"));
}

#[test]
fn manifest_rejects_oversized_file() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("halbarad-package.toml"),
        vec![b' '; 1024 * 1024 + 1],
    )
    .unwrap();
    let error = read_manifest(dir.path()).unwrap_err().to_string();
    assert!(error.contains("exceeds maximum size"));
}

#[tokio::test]
async fn add_git_materializes_registers_and_checks_updates() {
    let _serial = FORK_SENSITIVE_TEST_LOCK.lock().await;
    let home = tempfile::tempdir().unwrap();
    let git = Arc::new(FakeGit::new(COMMIT_A, &git_files(b"print('a')")));
    let mut manager = PackageManager::open(home.path().to_path_buf(), git.clone()).unwrap();

    let package = manager
        .add_git("https://github.com/acme/mume-tools.git", None)
        .await
        .unwrap();
    assert_eq!(package.alias, "acme/mume-tools");
    assert_eq!(
        package.kind,
        PackageKind::Git {
            source: "https://github.com/acme/mume-tools".to_owned(),
            commit: COMMIT_A.to_owned(),
        }
    );
    assert_eq!(package.scripts.len(), 1);
    assert!(package.scripts[0].path.ends_with("main.luau"));
    assert_eq!(
        std::fs::read_to_string(&package.scripts[0].path).unwrap(),
        "print('a')"
    );
    let reloaded =
        PackageManager::open(home.path().to_path_buf(), Arc::new(SystemGit::new())).unwrap();
    assert_eq!(reloaded.aliases(), ["acme/mume-tools"]);

    let check = manager.check_update("acme/mume-tools").await.unwrap();
    assert!(!check.update_available);

    git.set_remote(COMMIT_B, &git_files(b"print('b')"));
    let check = manager.check_update("acme/mume-tools").await.unwrap();
    assert!(check.update_available);
    assert_eq!(check.latest, COMMIT_B);
    // Check is read-only.
    assert_eq!(
        manager.resolve("acme/mume-tools").unwrap().kind,
        PackageKind::Git {
            source: "https://github.com/acme/mume-tools".to_owned(),
            commit: COMMIT_A.to_owned(),
        }
    );

    let outcome = manager.update("acme/mume-tools").await.unwrap();
    assert!(outcome.changed);
    assert_eq!(outcome.old_commit, COMMIT_A);
    assert_eq!(outcome.new_commit, COMMIT_B);
    assert_eq!(
        std::fs::read_to_string(&outcome.package.scripts[0].path).unwrap(),
        "print('b')"
    );
    assert!(
        manager
            .add_git(
                "https://github.com/acme/mume-tools",
                Some("acme/mume-tools")
            )
            .await
            .is_err()
    );
}

#[tokio::test]
async fn missing_store_fails_resolution_and_remove_allows_reinstall() {
    let _serial = FORK_SENSITIVE_TEST_LOCK.lock().await;
    let home = tempfile::tempdir().unwrap();
    let git = Arc::new(FakeGit::new(COMMIT_A, &git_files(b"print('a')")));
    let mut manager = PackageManager::open(home.path().to_path_buf(), git).unwrap();
    let alias = "acme/mume-tools";
    let package = manager
        .add_git("https://github.com/acme/mume-tools.git", None)
        .await
        .unwrap();
    std::fs::remove_dir_all(&package.root).unwrap();

    let resolve_error = manager.resolve(alias).unwrap_err().to_string();
    assert!(resolve_error.contains("package files missing"));
    assert!(resolve_error.contains(&package.root.display().to_string()));
    assert!(!resolve_error.contains("/packages remove"));

    let update_error = manager.update(alias).await.unwrap_err().to_string();
    assert!(update_error.contains("package files missing"));
    assert!(!update_error.contains("/packages remove"));
    assert!(manager.has_alias(alias));

    manager.remove(alias).unwrap();
    assert!(!manager.has_alias(alias));
    let reinstalled = manager
        .add_git("https://github.com/acme/mume-tools.git", None)
        .await
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(&reinstalled.scripts[0].path).unwrap(),
        "print('a')"
    );
}

#[tokio::test]
async fn update_does_not_repair_corrupt_store_and_remove_allows_reinstall() {
    let _serial = FORK_SENSITIVE_TEST_LOCK.lock().await;
    let home = tempfile::tempdir().unwrap();
    let git = Arc::new(FakeGit::new(COMMIT_A, &git_files(b"print('a')")));
    let mut manager = PackageManager::open(home.path().to_path_buf(), git.clone()).unwrap();
    let alias = "acme/mume-tools";
    let package = manager
        .add_git("https://github.com/acme/mume-tools.git", None)
        .await
        .unwrap();
    std::fs::remove_file(package.root.join("halbarad-package.toml")).unwrap();
    git.set_remote(COMMIT_B, &git_files(b"print('b')"));

    let resolve_error = manager.resolve(alias).unwrap_err().to_string();
    assert!(resolve_error.contains("store is invalid"));
    assert!(resolve_error.contains(&package.root.display().to_string()));
    assert!(!resolve_error.contains("/packages remove"));
    let update_error = manager.update(alias).await.unwrap_err().to_string();
    assert!(update_error.contains("store is invalid"));
    assert!(!update_error.contains("/packages remove"));
    assert_eq!(git_commit(&manager, alias), COMMIT_A);

    manager.remove(alias).unwrap();
    let reinstalled = manager
        .add_git("https://github.com/acme/mume-tools.git", None)
        .await
        .unwrap();
    assert_eq!(
        read_manifest(&reinstalled.root).unwrap().0.scripts,
        ["main.luau"]
    );
    assert_eq!(
        std::fs::read_to_string(&reinstalled.scripts[0].path).unwrap(),
        "print('b')"
    );
    assert!(reinstalled.root.exists());
}

#[tokio::test]
async fn reinstall_same_commit_does_not_replace_invalid_store() {
    let _serial = FORK_SENSITIVE_TEST_LOCK.lock().await;
    let home = tempfile::tempdir().unwrap();
    let git = Arc::new(FakeGit::new(COMMIT_A, &git_files(b"print('a')")));
    let mut manager = PackageManager::open(home.path().to_path_buf(), git).unwrap();
    let alias = "acme/mume-tools";
    let package = manager
        .add_git("https://github.com/acme/mume-tools.git", None)
        .await
        .unwrap();
    let manifest = package.root.join("halbarad-package.toml");
    std::fs::remove_file(&manifest).unwrap();

    manager.remove(alias).unwrap();
    let error = manager
        .add_git("https://github.com/acme/mume-tools.git", None)
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("store is invalid"), "{error}");
    assert!(
        error.contains(&package.root.display().to_string()),
        "{error}"
    );
    assert!(!manifest.exists());
    assert!(!manager.has_alias(alias));

    std::fs::remove_dir_all(&package.root).unwrap();
    let reinstalled = manager
        .add_git("https://github.com/acme/mume-tools.git", None)
        .await
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(&reinstalled.scripts[0].path).unwrap(),
        "print('a')"
    );
}

#[tokio::test]
async fn mutation_fails_when_package_lock_is_held() {
    let _serial = FORK_SENSITIVE_TEST_LOCK.lock().await;
    let home = tempfile::tempdir().unwrap();
    let packages_dir = home.path().join("packages");
    std::fs::create_dir_all(&packages_dir).unwrap();
    let lock_path = packages_dir.join(".lock");
    let holder = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .unwrap();
    holder.try_lock().unwrap();

    let package_dir = tempfile::tempdir().unwrap();
    std::fs::write(
        package_dir.path().join("halbarad-package.toml"),
        "schema = 1\nscripts = [\"main.luau\"]\n",
    )
    .unwrap();
    std::fs::write(package_dir.path().join("main.luau"), "print('ok')").unwrap();
    let git = Arc::new(FakeGit::new(COMMIT_A, &git_files(b"x = 1")));
    let mut manager = PackageManager::open(home.path().to_path_buf(), git).unwrap();

    let error = manager
        .add_local(package_dir.path(), Some("dev-tools"))
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("another Halbarad package operation is in progress"),
        "{error}"
    );
    assert!(error.contains(&lock_path.display().to_string()), "{error}");
    assert!(!manager.has_alias("dev-tools"));

    drop(holder);
    manager
        .add_local(package_dir.path(), Some("dev-tools"))
        .unwrap();
    assert!(manager.has_alias("dev-tools"));
}

#[tokio::test]
async fn mutation_fails_if_registry_changed_after_open() {
    let _serial = FORK_SENSITIVE_TEST_LOCK.lock().await;
    let home = tempfile::tempdir().unwrap();
    let package_one = tempfile::tempdir().unwrap();
    let package_two = tempfile::tempdir().unwrap();
    for dir in [package_one.path(), package_two.path()] {
        std::fs::write(
            dir.join("halbarad-package.toml"),
            "schema = 1\nscripts = [\"main.luau\"]\n",
        )
        .unwrap();
        std::fs::write(dir.join("main.luau"), "print('ok')").unwrap();
    }
    let git = Arc::new(FakeGit::new(COMMIT_A, &git_files(b"x = 1")));
    let mut first = PackageManager::open(home.path().to_path_buf(), git.clone()).unwrap();
    let mut second = PackageManager::open(home.path().to_path_buf(), git).unwrap();

    second.add_local(package_one.path(), Some("one")).unwrap();
    let error = first
        .add_local(package_two.path(), Some("two"))
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("changed outside this Halbarad process"),
        "{error}"
    );
    let reloaded =
        PackageManager::open(home.path().to_path_buf(), Arc::new(SystemGit::new())).unwrap();
    assert!(reloaded.has_alias("one"));
    assert!(!reloaded.has_alias("two"));
}

#[cfg(unix)]
#[test]
fn manifest_rejects_entry_symlink_escape() {
    let outside = tempfile::tempdir().unwrap();
    let outside_file = outside.path().join("outside.luau");
    std::fs::write(&outside_file, "x = 1").unwrap();
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("halbarad-package.toml"),
        "schema = 1\nscripts = [\"main.luau\"]\n",
    )
    .unwrap();
    std::os::unix::fs::symlink(&outside_file, dir.path().join("main.luau")).unwrap();
    let error = read_manifest(dir.path()).unwrap_err().to_string();
    assert!(error.contains("escapes package root"));
}

#[tokio::test]
async fn local_packages_register_resolve_and_remove() {
    let _serial = FORK_SENSITIVE_TEST_LOCK.lock().await;
    let home = tempfile::tempdir().unwrap();
    let package_dir = tempfile::tempdir().unwrap();
    std::fs::write(
        package_dir.path().join("halbarad-package.toml"),
        "schema = 1\nscripts = [\"main.luau\"]\n",
    )
    .unwrap();
    std::fs::write(package_dir.path().join("main.luau"), "print('local')").unwrap();
    let git = Arc::new(FakeGit::new(COMMIT_A, &git_files(b"x = 1")));
    let mut manager = PackageManager::open(home.path().to_path_buf(), git).unwrap();
    let package = manager
        .add_local(package_dir.path(), Some("dev-tools"))
        .unwrap();
    assert!(package.kind.is_local());
    assert_eq!(package.alias, "dev-tools");
    assert!(manager.is_local("dev-tools"));
    assert_eq!(
        manager.resolve("dev-tools").unwrap().scripts[0].path,
        package_dir.path().canonicalize().unwrap().join("main.luau")
    );
    assert!(
        manager
            .add_local(package_dir.path(), Some("dev-tools"))
            .is_err()
    );
    manager.remove("dev-tools").unwrap();
    assert!(manager.aliases().is_empty());
    assert!(manager.remove("dev-tools").is_err());
}

#[tokio::test]
async fn corrupt_mirror_fails_instead_of_reinitializing() {
    let dir = tempfile::tempdir().unwrap();
    let mirror = dir.path().join("mirror.git");
    std::fs::create_dir(&mirror).unwrap();
    let error = SystemGit::new()
        .fetch_commit("https://example.test/acme/mume-tools", &mirror, COMMIT_A)
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("Git mirror"), "{error}");
    assert!(error.contains("incomplete or invalid"), "{error}");
    assert!(error.contains(&mirror.display().to_string()), "{error}");
    assert!(mirror.exists());
}

#[tokio::test]
async fn system_git_backend_fetches_and_checks_out_a_local_repository() {
    let _serial = FORK_SENSITIVE_TEST_LOCK.lock().await;
    if std::process::Command::new("git")
        .arg("--version")
        .output()
        .is_err()
    {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let git_config = dir.path().join("gitconfig");
    std::fs::write(&git_config, "").unwrap();
    let run = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .current_dir(&repo)
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", &git_config)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {:?}: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };
    run(&["init", "-q"]);
    run(&["config", "user.name", "Test"]);
    run(&["config", "user.email", "test@example.test"]);
    std::fs::write(
        repo.join("halbarad-package.toml"),
        "schema = 1\nscripts = [\"main.luau\"]\n",
    )
    .unwrap();
    std::fs::write(repo.join("main.luau"), "print('git')").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(repo.join("run.luau"), "print('run')").unwrap();
        std::fs::set_permissions(
            repo.join("run.luau"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        std::os::unix::fs::symlink("main.luau", repo.join("link.luau")).unwrap();
    }
    run(&["add", "."]);
    run(&["commit", "-q", "-m", "initial"]);
    let commit = run(&["rev-parse", "HEAD"]).trim().to_owned();
    let source = repo.to_string_lossy().to_string();

    let git = SystemGit::with_timeout(Duration::from_secs(10))
        .with_env("GIT_CONFIG_NOSYSTEM", "1")
        .with_env("GIT_CONFIG_GLOBAL", git_config.into_os_string());
    assert_eq!(git.ls_remote_default_commit(&source).await.unwrap(), commit);
    let mirror = dir.path().join("mirror.git");
    git.fetch_commit(&source, &mirror, &commit).await.unwrap();
    let checkout = dir.path().join("checkout");
    std::fs::create_dir(&checkout).unwrap();
    git.checkout_commit(&mirror, &commit, &checkout)
        .await
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(checkout.join("main.luau")).unwrap(),
        "print('git')"
    );
    assert!(!checkout.join(".git").exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::read_link(checkout.join("link.luau")).unwrap(),
            Path::new("main.luau")
        );
        let mode = std::fs::metadata(checkout.join("run.luau"))
            .unwrap()
            .permissions()
            .mode();
        assert_ne!(mode & 0o111, 0);
    }
}
