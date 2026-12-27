use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use halbarad_package::{
    GitBackend, PackageKind, PackageManager, Registry, SystemGit, TreeEntry,
    normalize_https_source, parse_manifest, read_manifest, validate_alias,
};

const COMMIT_A: &str = "0123456789abcdef0123456789abcdef01234567";
const COMMIT_B: &str = "fedcba9876543210fedcba9876543210fedcba98";
const BLOB_MANIFEST: &str = "1111111111111111111111111111111111111111";
const BLOB_MAIN: &str = "2222222222222222222222222222222222222222";

struct FakeGit {
    remote: Mutex<String>,
    entries: Mutex<Vec<TreeEntry>>,
    blobs: Mutex<HashMap<String, Vec<u8>>>,
}

impl FakeGit {
    fn new(commit: &str, files: &[(&str, &[u8])]) -> Self {
        let mut entries = Vec::new();
        let mut blobs = HashMap::new();
        for (index, (path, data)) in files.iter().enumerate() {
            let oid = if *path == "halbarad-package.toml" {
                BLOB_MANIFEST.to_owned()
            } else if *path == "main.luau" {
                BLOB_MAIN.to_owned()
            } else {
                format!("{:040x}", index + 1000)
            };
            entries.push(TreeEntry {
                path: (*path).to_owned(),
                mode: "100644".to_owned(),
                oid: oid.clone(),
            });
            blobs.insert(oid, data.to_vec());
        }
        Self {
            remote: Mutex::new(commit.to_owned()),
            entries: Mutex::new(entries),
            blobs: Mutex::new(blobs),
        }
    }

    fn set_remote(&self, commit: &str, files: &[(&str, &[u8])]) {
        let replacement = Self::new(commit, files);
        *self.remote.lock().unwrap() = replacement.remote.lock().unwrap().clone();
        *self.entries.lock().unwrap() = replacement.entries.lock().unwrap().clone();
        *self.blobs.lock().unwrap() = replacement.blobs.lock().unwrap().clone();
    }
}

impl GitBackend for FakeGit {
    fn check_version<'a>(
        &'a self,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = halbarad_package::Result<()>> + Send + 'a>,
    > {
        Box::pin(async { Ok(()) })
    }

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

    fn list_tree<'a>(
        &'a self,
        _mirror: &'a Path,
        _commit: &'a str,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = halbarad_package::Result<Vec<TreeEntry>>> + Send + 'a>,
    > {
        Box::pin(async move { Ok(self.entries.lock().unwrap().clone()) })
    }

    fn read_blob<'a>(
        &'a self,
        _mirror: &'a Path,
        oid: &'a str,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = halbarad_package::Result<Vec<u8>>> + Send + 'a>,
    > {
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

fn git_files<'a>(main: &'a [u8]) -> Vec<(&'static str, &'a [u8])> {
    vec![
        (
            "halbarad-package.toml",
            br#"schema = 1
entry = "main.luau"
"# as &[u8],
        ),
        ("main.luau", main),
    ]
}

#[test]
fn registry_round_trips_and_rejects_unknown_fields() {
    let text = format!(
        "schema = 1\n\n[git.\"acme/mume-tools\"]\nsource = \"https://example.test/acme/mume-tools\"\ncommit = \"{COMMIT_A}\"\n\n[local.\"dev\"]\npath = \"/tmp/dev\"\n"
    );
    let registry = Registry::parse(&text).expect("valid registry");
    assert_eq!(
        registry.git.get("acme/mume-tools").unwrap().commit,
        COMMIT_A
    );
    assert_eq!(
        registry.local.get("dev").unwrap().path,
        Path::new("/tmp/dev")
    );
    assert_eq!(Registry::parse(&registry.render()).unwrap(), registry);
    assert!(Registry::parse("schema = 1\nunknown = true\n").is_err());
    assert!(Registry::parse("schema = 2\n").is_err());
    assert!(
        Registry::parse(&format!(
            "schema = 1\n\n[git.\"same\"]\nsource = \"https://example.test/a/b\"\ncommit = \"{COMMIT_A}\"\n\n[local.\"same\"]\npath = \"/tmp/same\"\n"
        ))
        .is_err()
    );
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
fn manifest_is_strict_and_contains_entry() {
    assert_eq!(
        parse_manifest("schema = 1\nentry = \"main.luau\"\n")
            .unwrap()
            .entry,
        "main.luau"
    );
    assert!(parse_manifest("schema = 1\nentry = \"main.luau\"\nversion = \"1.0.0\"\n").is_err());
    assert!(parse_manifest("schema = 2\nentry = \"main.luau\"\n").is_err());
    assert!(parse_manifest("schema = 1\nentry = \"../main.luau\"\n").is_err());

    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("halbarad-package.toml"),
        "schema = 1\nentry = \"main.luau\"\n",
    )
    .unwrap();
    assert!(read_manifest(dir.path()).is_err());
    std::fs::write(dir.path().join("main.luau"), "x = 1").unwrap();
    let (_, entry) = read_manifest(dir.path()).unwrap();
    assert_eq!(entry, dir.path().canonicalize().unwrap().join("main.luau"));
}

#[tokio::test]
async fn add_git_materializes_registers_and_checks_updates() {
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
    assert!(package.entry.ends_with("main.luau"));
    assert_eq!(
        std::fs::read_to_string(&package.entry).unwrap(),
        "print('a')"
    );
    let registry = Registry::load(&home.path().join("packages.toml")).unwrap();
    assert_eq!(registry.git.len(), 1);
    assert!(manager.aliases().contains(&"acme/mume-tools".to_owned()));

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
        std::fs::read_to_string(&outcome.package.entry).unwrap(),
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
async fn missing_store_guides_remove_and_reinstall() {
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
    assert!(resolve_error.contains(&format!("/packages remove {alias}")));
    assert!(resolve_error.contains("reinstall"));
    assert!(!resolve_error.contains("/packages update"));

    let update_error = manager.update(alias).await.unwrap_err().to_string();
    assert!(update_error.contains(&format!("/packages remove {alias}")));
    assert!(manager.has_alias(alias));

    manager.remove(alias).unwrap();
    assert!(!manager.has_alias(alias));
    let reinstalled = manager
        .add_git("https://github.com/acme/mume-tools.git", None)
        .await
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(&reinstalled.entry).unwrap(),
        "print('a')"
    );
}

#[tokio::test]
async fn update_does_not_repair_corrupt_store_and_reinstall_replaces_it() {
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
    assert!(resolve_error.contains(&format!("/packages remove {alias}")));
    let update_error = manager.update(alias).await.unwrap_err().to_string();
    assert!(update_error.contains(&format!("/packages remove {alias}")));
    assert_eq!(manager.registry().git.get(alias).unwrap().commit, COMMIT_A);

    manager.remove(alias).unwrap();
    let reinstalled = manager
        .add_git("https://github.com/acme/mume-tools.git", None)
        .await
        .unwrap();
    assert_eq!(
        read_manifest(&reinstalled.root).unwrap().0.entry,
        "main.luau"
    );
    assert_eq!(
        std::fs::read_to_string(&reinstalled.entry).unwrap(),
        "print('b')"
    );
}

#[tokio::test]
async fn materialization_rejects_unsafe_and_symlink_entries() {
    let home = tempfile::tempdir().unwrap();
    let traversal = Arc::new(FakeGit::new(
        COMMIT_A,
        &[
            (
                "halbarad-package.toml",
                b"schema = 1\nentry = \"main.luau\"\n",
            ),
            ("main.luau", b"x = 1"),
            ("../escape.luau", b"x = 2"),
        ],
    ));
    let mut manager = PackageManager::open(home.path().to_path_buf(), traversal).unwrap();
    let error = manager
        .add_git("https://example.test/acme/bad.git", None)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("unsafe package path"));
    assert!(manager.aliases().is_empty());

    let mut files = git_files(b"x = 1");
    files.push(("link", b"target"));
    let symlink_git = Arc::new(FakeGit::new(COMMIT_A, &files));
    // Replace mode of the added symlink entry.
    symlink_git.entries.lock().unwrap().last_mut().unwrap().mode = "120000".to_owned();
    let mut manager = PackageManager::open(home.path().to_path_buf(), symlink_git).unwrap();
    let error = manager
        .add_git("https://example.test/acme/symlink.git", None)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("unsupported symlink"));
    assert!(manager.aliases().is_empty());
}

#[test]
fn local_packages_register_resolve_and_remove() {
    let home = tempfile::tempdir().unwrap();
    let package_dir = tempfile::tempdir().unwrap();
    std::fs::write(
        package_dir.path().join("halbarad-package.toml"),
        "schema = 1\nentry = \"main.luau\"\n",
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
        manager.resolve("dev-tools").unwrap().entry,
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
async fn system_git_backend_reads_a_local_repository() {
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
    let run = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .current_dir(&repo)
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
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
        "schema = 1\nentry = \"main.luau\"\n",
    )
    .unwrap();
    std::fs::write(repo.join("main.luau"), "print('git')").unwrap();
    run(&["add", "."]);
    run(&["commit", "-q", "-m", "initial"]);
    let commit = run(&["rev-parse", "HEAD"]).trim().to_owned();
    let source = repo.to_string_lossy().to_string();

    let git = SystemGit::with_timeout(Duration::from_secs(10));
    if git.check_version().await.is_err() {
        return;
    }
    assert_eq!(git.ls_remote_default_commit(&source).await.unwrap(), commit);
    let mirror = dir.path().join("mirror.git");
    git.fetch_commit(&source, &mirror, &commit).await.unwrap();
    let entries = git.list_tree(&mirror, &commit).await.unwrap();
    assert!(entries.iter().any(|entry| entry.path == "main.luau"));
    let main = entries
        .iter()
        .find(|entry| entry.path == "main.luau")
        .unwrap();
    assert_eq!(
        git.read_blob(&mirror, &main.oid).await.unwrap(),
        b"print('git')"
    );
}
