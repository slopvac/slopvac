//! Git sources in `plugins sync` (bead 8l4.9.27; threat model F5, K11, N10, E8,
//! TM-40, TM-46). Repositories are local and reach the syncer through the
//! test-only rewrite seam, since a lock accepts `git+https://` alone.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
#![allow(
    clippy::allow_attributes_without_reason,
    reason = "TEMPORARY: burn-down in slopvac-8l4.2.32"
)]

use crate::common;
use crate::oci_server;
use crate::revocations;
use crate::signed_fixture;
use crate::support;
use slopvac_fs::fork_fence::FencedCommand as _;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use oci_server::{Response, Server};
use revocations::{ListServer, Root, Signed, list_json};
use slopvac_plugins::PluginError;
use slopvac_plugins::extract::{ExtractError, Limits, tree_hash_as};
use slopvac_plugins::launch::Launcher;
use slopvac_plugins::lock::Lockfile;
use slopvac_plugins::oci::{Anonymous, Client, Digest};
use slopvac_plugins::revoke::Revocations;
use slopvac_plugins::sign::KeyPolicy;
use slopvac_plugins::sync::{Change, Network, Store, SyncError, SyncReport, Syncer, status};

const NOW: &str = "2026-11-14T00:00:00Z";
/// The locked URL of every test repository; the seam maps it to a directory.
const LOCKED_HOST: &str = "https://git.test/";

/// The manifest of the data plugin `style` 1.0.0 that [`Remote::lock`] locks.
const STYLE_MANIFEST: &[u8] =
    b"schema_version = 3\nid = \"style\"\nversion = \"1.0.0\"\nslopvac_api = 1\nkind = \"data\"\n";

const FILES: &[(&str, &[u8])] = &[
    ("slopvac-plugin.toml", STYLE_MANIFEST),
    ("pack.toml", b"id = \"style\"\n"),
    ("rules/a.yml", b"rule: a\n"),
];

/// A scratch `git` run with no user or system config.
fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
        .env("GIT_AUTHOR_DATE", "2026-11-01T00:00:00Z")
        .env("GIT_COMMITTER_DATE", "2026-11-01T00:00:00Z")
        .args(args)
        .output_fenced()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

/// A source repository with one commit.
struct Remote {
    dir: support::Scratch,
    commit: String,
}

impl Remote {
    fn path(&self) -> PathBuf {
        self.dir.path().join("repo")
    }

    /// Commit `files` (mode 100644, or 100755 when the name is in `executable`).
    fn with_files(files: &[(&str, &[u8])], executable: &[&str]) -> Self {
        Self::build(|work| {
            for (name, data) in files {
                let path = work.join(name);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(&path, data).unwrap();
                git(work, &["add", "--", name]);
                if executable.contains(name) {
                    git(work, &["update-index", "--chmod=+x", "--", name]);
                }
            }
        })
    }

    fn build(fill: impl FnOnce(&Path)) -> Self {
        let dir = support::scratch();
        let work = dir.path().join("repo");
        fs::create_dir(&work).unwrap();
        git(&work, &["init", "--quiet"]);
        fill(&work);
        git(&work, &["commit", "--quiet", "--allow-empty", "-m", "pack"]);
        let commit = git(&work, &["rev-parse", "HEAD"]);
        Self { dir, commit }
    }

    /// A repository whose history is `first`, then `second` (which replaces the
    /// files). Returns the repository and the commit of `first`.
    fn history(first: &[(&str, &[u8])], second: &[(&str, &[u8])]) -> (Self, String) {
        let remote = Self::with_files(first, &[]);
        let earlier = remote.commit.clone();
        let work = remote.path();
        git(&work, &["rm", "-r", "-q", "--", "."]);
        for (name, data) in second {
            let path = work.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, data).unwrap();
            git(&work, &["add", "--", name]);
        }
        git(&work, &["commit", "--quiet", "-m", "second"]);
        let head = git(&work, &["rev-parse", "HEAD"]);
        assert_ne!(head, earlier);
        (
            Self {
                commit: head,
                ..remote
            },
            earlier,
        )
    }

    fn lock(&self, digest: &str) -> Lockfile {
        Self::lock_at(&self.commit, digest)
    }

    fn lock_at(commit: &str, digest: &str) -> Lockfile {
        let text = format!(
            "schema_version = 3\n\n[[plugins]]\nid = \"style\"\nkind = \"data\"\nversion = \"1.0.0\"\n\
             slopvac_api = 1\nsource = \"git+{LOCKED_HOST}repo@{commit}\"\ndigest = \"{digest}\"\n",
        );
        Lockfile::parse(&text).unwrap()
    }

    /// The `file://` prefix that stands in for the locked host.
    fn served_from(&self) -> String {
        format!("file://{}/", self.dir.path().display())
    }
}

/// The tree hash of `files`, computed on a plain directory, not through git.
fn expected_digest(files: &[(&str, &[u8])]) -> String {
    let dir = support::scratch();
    for (name, data) in files {
        let path = dir.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
    }
    tree_hash_as(dir.path(), slopvac_plugins::extract::ExecSource::Modes)
        .unwrap()
        .to_string()
}

struct Env {
    data: support::Scratch,
    project: support::Scratch,
    root: Root,
    list: ListServer,
}

impl Env {
    fn new() -> Self {
        let root = Root::new();
        let empty = Signed::by(
            &root,
            list_json("2026-11-01T00:00:00Z", "2026-12-01T00:00:00Z", &[], &[]),
        );
        Self {
            data: support::scratch(),
            project: support::scratch(),
            root,
            list: ListServer::start(Some(empty)),
        }
    }

    fn store(&self) -> Store {
        Store::new(self.data.path().join("slopvac"))
    }

    fn sync(
        &self,
        network: Network<'_>,
        remote: &Remote,
        lock: &Lockfile,
    ) -> Result<SyncReport, SyncError> {
        self.sync_with(network, remote, lock, Limits::default())
    }

    fn sync_with(
        &self,
        network: Network<'_>,
        remote: &Remote,
        lock: &Lockfile,
        limits: Limits,
    ) -> Result<SyncReport, SyncError> {
        self.sync_from(network, &remote.served_from(), lock, limits)
    }

    /// Sync with the locked host standing in for `served_from`.
    fn sync_from(
        &self,
        network: Network<'_>,
        served_from: &str,
        lock: &Lockfile,
        limits: Limits,
    ) -> Result<SyncReport, SyncError> {
        self.sync_capped(network, served_from, lock, limits, None)
    }

    /// Like `sync_from`, with a memory limit for `git` in place of the default.
    fn sync_capped(
        &self,
        network: Network<'_>,
        served_from: &str,
        lock: &Lockfile,
        limits: Limits,
        memory: Option<u64>,
    ) -> Result<SyncReport, SyncError> {
        let launcher = Launcher::Program(launcher().into());
        self.sync_through(launcher, network, served_from, lock, limits, memory)
    }

    /// Like `sync_capped`, with `launcher` as the program that runs `git`.
    fn sync_through(
        &self,
        launcher: Launcher,
        network: Network<'_>,
        served_from: &str,
        lock: &Lockfile,
        limits: Limits,
        memory: Option<u64>,
    ) -> Result<SyncReport, SyncError> {
        let store = self.store();
        let revocations = Revocations::new(
            self.data.path().join("state"),
            vec![self.root.public()],
            self.list.source(),
            NOW,
        )
        .unwrap();
        let policy = KeyPolicy::default();
        let syncer = Syncer::new(&store, network, &policy, self.project.path(), &revocations)
            .with_limits(limits)
            .with_launcher(launcher)
            .with_git_rewrite_for_tests(LOCKED_HOST, served_from);
        match memory {
            Some(bytes) => syncer.with_git_memory_for_tests(bytes),
            None => syncer,
        }
        .sync(lock)
    }

    /// Sync in `store`, which the caller built, with the git source served from `remote`, and
    /// with `python` when it is given.
    fn sync_in(
        &self,
        store: &Store,
        remote: &Remote,
        lock: &Lockfile,
        python: Option<slopvac_plugins::sync::PythonBuild<'_>>,
    ) -> Result<SyncReport, SyncError> {
        let c = client();
        let revocations = Revocations::new(
            self.data.path().join("state"),
            vec![self.root.public()],
            self.list.source(),
            NOW,
        )
        .unwrap();
        let policy = KeyPolicy::default();
        let syncer = Syncer::new(
            store,
            Network::Online(&c),
            &policy,
            self.project.path(),
            &revocations,
        )
        .with_launcher(Launcher::Program(launcher().into()))
        .with_git_rewrite_for_tests(LOCKED_HOST, &remote.served_from());
        match python {
            Some(build) => syncer.with_python(build),
            None => syncer,
        }
        .sync(lock)
    }

    fn trees(&self) -> Vec<PathBuf> {
        fs::read_dir(self.data.path().join("slopvac/trees")).map_or_default(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .is_some_and(|n| n.to_string_lossy().starts_with("tree-"))
                })
                .collect()
        })
    }

    fn assert_no_trees(&self) {
        let trees = self.trees();
        assert!(trees.is_empty(), "unexpected trees: {trees:?}");
    }
}

/// The package's launcher binary, which runs `git` under resource limits.
fn launcher() -> &'static str {
    env!("CARGO_BIN_EXE_slopvac-plugin-launcher")
}

fn client() -> Client {
    Client::with_loopback_http_for_tests(Box::new(Anonymous))
}

fn git_error(err: &SyncError) -> &str {
    match err {
        SyncError::Git { why, .. } => why,
        other => panic!("not a git error: {other:?}"),
    }
}

#[test]
fn a_commit_whose_tree_matches_the_lock_is_installed_without_git_metadata() {
    let remote = Remote::with_files(FILES, &[]);
    let env = Env::new();
    let c = client();
    let lock = remote.lock(&expected_digest(FILES));

    let report = env.sync(Network::Online(&c), &remote, &lock).unwrap();

    assert_eq!(report.plugins[0].change, Change::Installed);
    let tree = &report.plugins[0].tree;
    assert_eq!(fs::read(tree.join("rules/a.yml")).unwrap(), b"rule: a\n");
    assert_eq!(
        fs::read(tree.join("pack.toml")).unwrap(),
        b"id = \"style\"\n"
    );
    assert!(!tree.join(".git").exists());
    let mut names: Vec<String> = fs::read_dir(tree)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, ["pack.toml", "rules", "slopvac-plugin.toml"]);
    let states = status(&env.store(), env.project.path(), &lock).unwrap();
    assert!(states[0].is_recorded(), "{states:?}");
}

/// The files of a plugin whose manifest declares the code kind.
const CODE_FILES: &[(&str, &[u8])] = &[(
    "slopvac-plugin.toml",
    b"schema_version = 3\nid = \"style\"\nversion = \"1.0.0\"\nslopvac_api = 1\nkind = \"code\"\n\n\
      [plugin]\ncommand = \"plugin\"\nnetwork = false\nhooks = []\n\
      features = { required = [], optional = [] }\n",
)];

/// A commit whose manifest declares another kind than the lock is refused before its tree
/// reaches the store: no tree and no record are left.
#[test]
fn a_git_tree_whose_manifest_has_another_kind_than_the_lock_publishes_nothing() {
    let remote = Remote::with_files(CODE_FILES, &[]);
    let env = Env::new();
    let c = client();
    let lock = remote.lock(&expected_digest(CODE_FILES));

    let err = env.sync(Network::Online(&c), &remote, &lock).unwrap_err();

    assert!(
        matches!(&err, SyncError::ManifestMismatch { .. }),
        "{err:?}"
    );
    assert_eq!(err.code(), "plugin-manifest-mismatch");
    env.assert_no_trees();
    let states = status(&env.store(), env.project.path(), &lock).unwrap();
    assert!(!states[0].is_recorded(), "{states:?}");
}

/// A stored tree whose manifest declares another kind than the lock is refused before sync
/// records it for the locked digest.
#[test]
fn a_stored_git_tree_whose_manifest_has_another_kind_than_the_lock_is_not_recorded() {
    let remote = Remote::with_files(CODE_FILES, &[]);
    let env = Env::new();
    let c = client();
    let as_data = remote.lock(&expected_digest(CODE_FILES));
    let as_code = Lockfile::parse(
        &as_data
            .to_toml()
            .replace("kind = \"data\"", "kind = \"code\""),
    )
    .unwrap();
    env.sync(Network::Online(&c), &remote, &as_code).unwrap();
    // The record is lost, so only the refused sync below could write it again.
    fs::remove_dir_all(env.data.path().join("slopvac/refs")).unwrap();

    let err = env
        .sync(Network::Online(&c), &remote, &as_data)
        .unwrap_err();

    assert_eq!(err.code(), "plugin-manifest-mismatch");
    let states = status(&env.store(), env.project.path(), &as_data).unwrap();
    assert!(!states[0].is_recorded(), "{states:?}");
}

/// A git tree changed after the pass that checked it against the lock is refused, and nothing is
/// installed: the install never takes the hash of the changed tree for the locked one.
#[test]
fn a_staged_git_tree_changed_after_it_was_checked_is_refused() {
    let remote = Remote::with_files(FILES, &[]);
    let env = Env::new();
    let lock = remote.lock(&expected_digest(FILES));
    let store = env
        .store()
        .with_read_observer(std::sync::Arc::new(|path: &Path| {
            let rule = path.join("rules/a.yml");
            if path.file_name().is_some_and(|n| n == "tree") && rule.exists() {
                fs::write(rule, b"rule: swapped\n").unwrap();
            }
        }));

    let result = env.sync_in(&store, &remote, &lock, None);

    let err = result.unwrap_err();
    assert!(
        matches!(
            &err,
            SyncError::Extract {
                source: slopvac_plugins::extract::ExtractError::Tampered { .. },
                ..
            }
        ),
        "{err:?}"
    );
    env.assert_no_trees();
}

const PY_MANIFEST: &str = "schema_version = 3\nid = \"py\"\nversion = \"1.0.0\"\nslopvac_api = 1\nkind = \"code\"\n\n[plugin]\ncommand = \"plugin.py\"\nruntime = \"python\"\npython = \"3.12\"\nnetwork = false\nhooks = []\nfeatures = { required = [], optional = [] }\n";
const PY_FILES: &[(&str, &[u8])] = &[
    ("slopvac-plugin.toml", PY_MANIFEST.as_bytes()),
    ("plugin.py", b"print('plugin')\n"),
    (
        "pylock.toml",
        b"lock-version = \"1.0\"\ncreated-by = \"test\"\n",
    ),
];

/// Where the tree of a plugin under test comes from.
#[derive(Clone, Copy, Debug)]
enum Source {
    /// An archive in the project, `dist/py.tar.gz`.
    Archive,
    /// A commit of a git repository.
    Git,
}

/// A manifest that is missing, is not UTF-8, is not TOML or names no kind cannot match the locked
/// kind. Sync refuses the plugin before it publishes or records the tree, from an archive and
/// from git alike, so no environment is built, though the lock names a Python code plugin.
/// Only a manifest that is not UTF-8 keeps a source: it is `ManifestNotUtf8`, whose source is the
/// `Utf8Error`, which holds offsets only. The other cases are `ManifestNoKind`, with no source.
#[cfg(unix)]
#[rstest::rstest]
#[case::missing(None, false)]
#[case::not_utf8(
    Some(
        &b"# \xff\nschema_version = 3\nid = \"py\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
           kind = \"code\"\n"[..]
    ),
    true
)]
#[case::not_toml(Some(&b"kind = \"code\"\nthis line is not toml\n"[..]), false)]
#[case::no_kind(
    Some(&b"schema_version = 3\nid = \"py\"\nversion = \"1.0.0\"\nslopvac_api = 1\n"[..]),
    false
)]
fn a_manifest_that_names_no_kind_is_refused_before_the_tree_is_published(
    #[case] manifest: Option<&[u8]>,
    #[case] not_utf8: bool,
    #[values(Source::Archive, Source::Git)] source: Source,
) {
    use common::fake_uv::{Fake, fake_uv};
    use slopvac_plugins::pyenv::EnvStore;
    use slopvac_plugins::sync::PythonBuild;

    let mut files: Vec<(&str, &[u8])> = vec![
        ("plugin.py", b"print('plugin')\n"),
        (
            "pylock.toml",
            b"lock-version = \"1.0\"\ncreated-by = \"test\"\n",
        ),
    ];
    if let Some(manifest) = manifest {
        files.push(("slopvac-plugin.toml", manifest));
    }
    let env = Env::new();
    let remote = Remote::with_files(&files, &[]);
    let (locked_source, digest) = match source {
        Source::Archive => {
            let archive = signed_fixture::targz(&files);
            fs::create_dir_all(env.project.path().join("dist")).unwrap();
            fs::write(env.project.path().join("dist/py.tar.gz"), &archive).unwrap();
            (
                "dist/py.tar.gz".to_owned(),
                Digest::of(&archive).to_string(),
            )
        }
        Source::Git => (
            format!("git+{LOCKED_HOST}repo@{}", remote.commit),
            expected_digest(&files),
        ),
    };
    let lock = Lockfile::parse(&format!(
        "schema_version = 3\n\n[[plugins]]\nid = \"py\"\nkind = \"code\"\nversion = \"1.0.0\"\n\
         slopvac_api = 1\nsource = \"{locked_source}\"\ndigest = \"{digest}\"\n",
    ))
    .unwrap();
    let uv = fake_uv(&env.data.path().join("uv-bin"), &Fake::real());
    let envs = EnvStore::open(env.data.path().join("envs"), env.project.path());
    let build = PythonBuild {
        envs: &envs,
        uv: Some(&uv),
        python_install_dir: Path::new("/nonexistent/uv-python"),
        manifests: &crate::common::FixtureManifests,
    };

    let result = env.sync_in(&env.store(), &remote, &lock, Some(build));

    let err = result.as_ref().err();
    assert_eq!(err.map(SyncError::code), Some("plugin-manifest-mismatch"));
    assert_eq!(
        err.map(ToString::to_string).as_deref(),
        Some(
            "plugin `py`: the installed manifest is missing, is not valid TOML or names no kind, so it cannot match the lock"
        )
    );
    let source = err.and_then(std::error::Error::source);
    if not_utf8 {
        assert!(
            matches!(err, Some(SyncError::ManifestNotUtf8 { .. })),
            "{err:?}"
        );
        assert!(
            source.is_some_and(|s| s.downcast_ref::<std::str::Utf8Error>().is_some()),
            "{source:?}"
        );
    } else {
        assert!(
            matches!(err, Some(SyncError::ManifestNoKind { .. })),
            "{err:?}"
        );
        assert!(source.is_none(), "{source:?}");
    }
    env.assert_no_trees();
    let states = status(&env.store(), env.project.path(), &lock).unwrap();
    assert!(!states[0].is_recorded(), "{states:?}");
    // A record without its tree also reads as not recorded, so the file itself is checked. The
    // store keeps it at `refs/<hex of the locked digest>` under its root.
    let digest = lock.plugins()[0].digest.to_string();
    let record = env
        .store()
        .root()
        .join("refs")
        .join(digest.strip_prefix("sha256:").unwrap());
    assert!(
        matches!(fs::symlink_metadata(&record), Err(e) if e.kind() == std::io::ErrorKind::NotFound),
        "a record was written for the locked digest"
    );
    assert!(
        !env.data.path().join("envs").exists(),
        "an environment directory was made"
    );
}

/// A stored git tree whose manifest changes after the pass that checked it is still synced from
/// the manifest that was checked.
#[cfg(unix)]
#[test]
fn a_stored_git_tree_is_synced_from_the_manifest_that_was_checked() {
    use std::os::unix::fs::PermissionsExt;

    use common::fake_uv::{Fake, fake_uv};
    use slopvac_plugins::pyenv::EnvStore;
    use slopvac_plugins::sync::PythonBuild;

    let remote = Remote::with_files(PY_FILES, &[]);
    let env = Env::new();
    let digest = expected_digest(PY_FILES);
    let lock = Lockfile::parse(&format!(
        "schema_version = 3\n\n[[plugins]]\nid = \"py\"\nkind = \"code\"\nversion = \"1.0.0\"\n\
         slopvac_api = 1\nsource = \"git+{LOCKED_HOST}repo@{}\"\ndigest = \"{digest}\"\n",
        remote.commit
    ))
    .unwrap();
    let uv = fake_uv(&env.data.path().join("uv-bin"), &Fake::real());
    let envs = EnvStore::open(env.data.path().join("envs"), env.project.path());
    let build = || PythonBuild {
        envs: &envs,
        uv: Some(&uv),
        python_install_dir: Path::new("/nonexistent/uv-python"),
        manifests: &crate::common::FixtureManifests,
    };
    let first = env
        .sync_in(&env.store(), &remote, &lock, Some(build()))
        .unwrap();
    let key = first.plugins[0].python_env.clone();
    assert!(key.is_some());

    // The second sync finds the tree in the store. After it is checked, its manifest changes.
    let swapped = PY_MANIFEST.replace("python = \"3.12\"", "python = \"3.11\"");
    let store = env
        .store()
        .with_read_observer(std::sync::Arc::new(move |path: &Path| {
            let manifest = path.join("slopvac-plugin.toml");
            if path
                .file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("tree-"))
                && manifest.exists()
            {
                fs::set_permissions(&manifest, fs::Permissions::from_mode(0o644)).unwrap();
                fs::write(&manifest, &swapped).unwrap();
            }
        }));
    let second = env.sync_in(&store, &remote, &lock, Some(build())).unwrap();

    assert_eq!(second.plugins[0].change, Change::Unchanged);
    assert_eq!(second.plugins[0].python_env, key);
    // The observer did swap the file: the tree on disk holds the replacement.
    assert_eq!(
        fs::read_to_string(second.plugins[0].tree.join("slopvac-plugin.toml")).unwrap(),
        PY_MANIFEST.replace("python = \"3.12\"", "python = \"3.11\"")
    );
}

#[test]
fn a_second_online_sync_uses_the_stored_tree() {
    let remote = Remote::with_files(FILES, &[]);
    let env = Env::new();
    let c = client();
    let lock = remote.lock(&expected_digest(FILES));
    env.sync(Network::Online(&c), &remote, &lock).unwrap();
    // The repository is gone; only the stored tree can satisfy the sync now.
    fs::remove_dir_all(remote.path()).unwrap();

    let again = env.sync(Network::Online(&c), &remote, &lock).unwrap();

    assert_eq!(again.plugins[0].change, Change::Unchanged);
}

/// This test binary never calls `launch::intercept`, so the current
/// executable is not a launcher.
#[test]
fn a_program_without_the_launcher_entry_point_syncs_no_git_source() {
    let remote = Remote::with_files(FILES, &[]);
    let env = Env::new();
    let c = client();
    let lock = remote.lock(&expected_digest(FILES));

    let err = env
        .sync_through(
            Launcher::CurrentExe,
            Network::Online(&c),
            &remote.served_from(),
            &lock,
            Limits::default(),
            None,
        )
        .unwrap_err();

    let SyncError::Launcher { source, .. } = &err else {
        panic!("{err:?}");
    };
    assert_eq!(*source, PluginError::LauncherNotInstalled);
    assert_eq!(err.code(), "launcher-not-installed");
    assert_eq!(err.exit_code(), 2);
    assert_eq!(
        err.to_string(),
        "plugin `style`: the running program did not install the slopvac plugin launcher, \
         so plugins and git plugin sources cannot start"
    );
    env.assert_no_trees();
    // A refused sync has no side effects: no revocation fetch, no store, no
    // state directory.
    assert_eq!(env.list.fetches(), 0);
    let left: Vec<_> = fs::read_dir(env.data.path()).unwrap().collect();
    assert!(left.is_empty(), "unexpected entries: {left:?}");
}

#[test]
fn tm31_a_pinned_commit_whose_tree_differs_from_the_lock_exits_2_and_installs_nothing() {
    let remote = Remote::with_files(FILES, &[]);
    let env = Env::new();
    let c = client();
    let other = expected_digest(&[("pack.toml", b"id = \"other\"\n")]);
    let lock = remote.lock(&other);

    let err = env.sync(Network::Online(&c), &remote, &lock).unwrap_err();

    let SyncError::DigestMismatch {
        expected, actual, ..
    } = &err
    else {
        panic!("{err:?}");
    };
    assert_eq!(expected, &other);
    assert_eq!(actual, &expected_digest(FILES));
    assert_eq!(err.code(), "digest-mismatch");
    assert_eq!(err.exit_code(), 2);
    env.assert_no_trees();
}

#[test]
fn offline_with_a_cold_cache_names_the_plugin_and_digest() {
    let remote = Remote::with_files(FILES, &[]);
    let env = Env::new();
    let digest = expected_digest(FILES);
    let lock = remote.lock(&digest);

    let err = env.sync(Network::Offline, &remote, &lock).unwrap_err();

    assert_eq!(err.code(), "offline-plugin-missing");
    assert!(err.to_string().contains(&digest), "{err}");
    env.assert_no_trees();
}

#[test]
fn offline_with_a_warm_cache_installs_nothing_new_and_needs_no_git() {
    let remote = Remote::with_files(FILES, &[]);
    let env = Env::new();
    let c = client();
    let lock = remote.lock(&expected_digest(FILES));
    let first = env.sync(Network::Online(&c), &remote, &lock).unwrap();
    fs::remove_dir_all(remote.path()).unwrap();

    let offline = env.sync(Network::Offline, &remote, &lock).unwrap();

    assert_eq!(offline.plugins[0].change, Change::Unchanged);
    assert_eq!(offline.plugins[0].tree, first.plugins[0].tree);
}

/// A stored tree that cannot be opened for a reason other than its absence, such as descriptor
/// exhaustion, fails the sync with that error instead of passing for a cold cache
/// (slopvac-8l4.9.185).
#[test]
fn a_stored_git_tree_that_cannot_be_opened_fails_with_the_open_error() {
    let remote = Remote::with_files(FILES, &[]);
    let env = Env::new();
    let c = client();
    let lock = remote.lock(&expected_digest(FILES));
    env.sync(Network::Online(&c), &remote, &lock).unwrap();
    let store = env.store().with_tree_open_fault(24);
    let revocations = Revocations::new(
        env.data.path().join("state"),
        vec![env.root.public()],
        env.list.source(),
        NOW,
    )
    .unwrap();
    let policy = KeyPolicy::default();

    let err = Syncer::new(
        &store,
        Network::Offline,
        &policy,
        env.project.path(),
        &revocations,
    )
    .with_launcher(Launcher::Program(launcher().into()))
    .with_git_rewrite_for_tests(LOCKED_HOST, &remote.served_from())
    .sync(&lock)
    .unwrap_err();

    assert!(matches!(err, SyncError::Extract { .. }), "{err:?}");
    assert!(err.to_string().contains("os error 24"), "{err}");
}

#[cfg(unix)]
fn edit_stored_file(tree: &Path) {
    let file = tree.join("rules/a.yml");
    let mut perms = fs::metadata(&file).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    perms.set_readonly(false);
    fs::set_permissions(&file, perms).unwrap();
    fs::write(&file, b"rule: evil\n").unwrap();
}

#[cfg(unix)]
#[test]
fn e8_a_modified_stored_tree_is_refused_offline_and_repaired_online() {
    let remote = Remote::with_files(FILES, &[]);
    let env = Env::new();
    let c = client();
    let lock = remote.lock(&expected_digest(FILES));
    let first = env.sync(Network::Online(&c), &remote, &lock).unwrap();
    let tree = first.plugins[0].tree.clone();

    edit_stored_file(&tree);
    let err = env.sync(Network::Offline, &remote, &lock).unwrap_err();
    assert!(matches!(err, SyncError::CacheTampered { .. }), "{err:?}");
    env.assert_no_trees();

    let again = env.sync(Network::Online(&c), &remote, &lock).unwrap();
    assert_eq!(again.plugins[0].change, Change::Installed);
    assert_eq!(fs::read(tree.join("rules/a.yml")).unwrap(), b"rule: a\n");

    edit_stored_file(&tree);
    let repaired = env.sync(Network::Online(&c), &remote, &lock).unwrap();
    assert_eq!(repaired.plugins[0].change, Change::Reinstalled);
    assert_eq!(fs::read(tree.join("rules/a.yml")).unwrap(), b"rule: a\n");
}

/// Grow the stored tree past the 256 MiB tree budget with a sparse file, so the test writes no
/// real data. The tree passed that budget when sync stored it, so it changed since.
#[cfg(unix)]
fn grow_stored_tree_over_budget(tree: &Path) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(tree, fs::Permissions::from_mode(0o755)).unwrap();
    let big = fs::File::create(tree.join("big.bin")).unwrap();
    big.set_len((256 << 20) + 1).unwrap();
}

#[cfg(unix)]
#[test]
fn an_over_budget_stored_git_tree_is_tampered_and_evicted_offline() {
    let remote = Remote::with_files(FILES, &[]);
    let env = Env::new();
    let c = client();
    let lock = remote.lock(&expected_digest(FILES));
    let tree = env
        .sync(Network::Online(&c), &remote, &lock)
        .unwrap()
        .plugins[0]
        .tree
        .clone();
    grow_stored_tree_over_budget(&tree);

    let err = env.sync(Network::Offline, &remote, &lock).unwrap_err();

    assert_eq!(err.code(), "cache-tampered", "{err:?}");
    assert!(!tree.join("big.bin").exists(), "the tree was kept");
    env.assert_no_trees();
}

#[cfg(unix)]
#[test]
fn an_over_budget_stored_git_tree_is_repaired_online_with_a_fetch() {
    let remote = Remote::with_files(FILES, &[]);
    let env = Env::new();
    let c = client();
    let lock = remote.lock(&expected_digest(FILES));
    let recorder = Recorder::new();
    let sync = |network| {
        env.sync_through(
            recorder.launcher(),
            network,
            &remote.served_from(),
            &lock,
            Limits::default(),
            None,
        )
    };
    let tree = sync(Network::Online(&c)).unwrap().plugins[0].tree.clone();
    let starts = recorder.log();
    assert_ne!(starts, "", "the first sync started no git");
    grow_stored_tree_over_budget(&tree);

    let repaired = sync(Network::Online(&c)).unwrap();

    assert_eq!(repaired.plugins[0].change, Change::Reinstalled);
    assert!(!tree.join("big.bin").exists(), "the tree was kept");
    assert_ne!(recorder.log(), starts, "git did not start again");
}

/// The files of the tree the umask tests sync: nested directories. No file is executable:
/// a umask that clears the owner's bits also drops the executable bit of a staged file, which
/// is a separate matter from the directories.
#[cfg(unix)]
const UMASK_FILES: &[(&str, &[u8])] = &[
    ("slopvac-plugin.toml", STYLE_MANIFEST),
    ("rules/deep/a.yml", b"rule: a\n"),
    ("bin/data.txt", b"data\n"),
];

#[cfg(unix)]
const UMASK_CHILD: &str = "SLOPVAC_TEST_SYNC_UMASK_CHILD";

/// The child half of the test below. It does nothing unless that test runs it. It builds its
/// repository under the inherited umask, then sets the umask named in the environment for the
/// sync, and prints the digest of the synced tree.
#[cfg(unix)]
#[test]
fn umask_sync_child() {
    let Some(umask) = std::env::var_os(UMASK_CHILD) else {
        return;
    };
    let umask = rustix::fs::RawMode::from_str_radix(&umask.to_string_lossy(), 8).unwrap();
    let remote = Remote::with_files(UMASK_FILES, &[]);
    let env = Env::new();
    let c = client();
    // The digest comes from a plain directory with the same files, built under the
    // inherited umask, so the sync must reproduce it exactly.
    let dir = support::scratch();
    for (name, data) in UMASK_FILES {
        let path = dir.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, data).unwrap();
    }
    let digest = tree_hash_as(dir.path(), slopvac_plugins::extract::ExecSource::Modes)
        .unwrap()
        .to_string();
    rustix::process::umask(rustix::fs::Mode::from_raw_mode(umask));
    let report = env
        .sync(Network::Online(&c), &remote, &remote.lock(&digest))
        .unwrap();
    // Hash the installed tree itself, so a wrong install fails even when it matches the lock.
    let installed = tree_hash_as(
        &report.plugins[0].tree,
        slopvac_plugins::extract::ExecSource::Modes,
    )
    .unwrap();
    println!("DIGEST={installed} {:?}", report.plugins[0].change);
}

/// The digest line of a child run under `umask`, or its output when it failed.
#[cfg(unix)]
fn umask_sync_digest(umask: &str) -> Result<String, String> {
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "sync_git::umask_sync_child", "--nocapture"])
        .env(UMASK_CHILD, umask)
        .output_fenced()
        .unwrap();
    let shown = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let digest = shown
        .lines()
        .find_map(|l| l.strip_prefix("DIGEST="))
        .map(str::to_owned);
    match digest {
        Some(d) if out.status.success() => Ok(d),
        _ => Err(shown),
    }
}

#[cfg(unix)]
#[test]
fn a_git_sync_under_umask_0177_installs_the_tree_that_umask_0022_installs() {
    let normal = umask_sync_digest("022").unwrap_or_else(|e| panic!("umask 022: {e}"));
    let strict = umask_sync_digest("177").unwrap_or_else(|e| panic!("umask 177: {e}"));
    assert_eq!(strict, normal);
}

const STAGED_GIT_CHILD: &str = "SLOPVAC_TEST_STAGED_GIT_CHILD";

/// The git plugins the staged-trees child syncs, more than the descriptors it leaves free.
const STAGED_GIT_PLUGINS: usize = 40;

/// The descriptors the staged-trees child leaves free when it lowers its limit before the sync.
const STAGED_GIT_SPARE: usize = 32;

/// The child half of the test below. It does nothing unless that test runs it. It commits one
/// repository for each plugin, lowers its descriptor limit to what it holds and
/// [`STAGED_GIT_SPARE`] more, and syncs every plugin.
#[cfg(unix)]
#[test]
fn staged_git_trees_child() {
    use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
    use std::fmt::Write as _;
    if std::env::var_os(STAGED_GIT_CHILD).is_none() {
        return;
    }
    let served = support::scratch();
    let mut text = String::from("schema_version = 3\n");
    for i in 0..STAGED_GIT_PLUGINS {
        let id = format!("p-{i:03}");
        let manifest = format!(
            "schema_version = 3\nid = \"{id}\"\nversion = \"1.0.0\"\nslopvac_api = 1\nkind = \"data\"\n"
        );
        let work = served.path().join(&id);
        fs::create_dir(&work).unwrap();
        git(&work, &["init", "--quiet"]);
        fs::write(work.join("slopvac-plugin.toml"), &manifest).unwrap();
        git(&work, &["add", "--", "slopvac-plugin.toml"]);
        git(&work, &["commit", "--quiet", "-m", "pack"]);
        let commit = git(&work, &["rev-parse", "HEAD"]);
        let digest = expected_digest(&[("slopvac-plugin.toml", manifest.as_bytes())]);
        write!(
            text,
            "\n[[plugins]]\nid = \"{id}\"\nkind = \"data\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             source = \"git+{LOCKED_HOST}{id}@{commit}\"\ndigest = \"{digest}\"\n",
        )
        .unwrap();
    }
    let lock = Lockfile::parse(&text).unwrap();
    let env = Env::new();
    let c = client();
    let served_from = format!("file://{}/", served.path().display());
    let held = fs::read_dir("/dev/fd").unwrap().count();
    let hard = getrlimit(Resource::Nofile).maximum;
    setrlimit(
        Resource::Nofile,
        Rlimit {
            current: Some(u64::try_from(held + STAGED_GIT_SPARE).unwrap()),
            maximum: hard,
        },
    )
    .unwrap();
    let report = env
        .sync_from(Network::Online(&c), &served_from, &lock, Limits::default())
        .unwrap();
    assert_eq!(report.plugins.len(), STAGED_GIT_PLUGINS);
    println!("STAGED_GIT_TREES_INSTALLED");
}

/// A sync stages every git tree before it installs the first, and a staged tree that waits holds
/// no descriptor, so a sync of more git plugins than the descriptors it has free installs them all
/// (slopvac-8l4.9.185). The child process lowers its own limit.
#[cfg(unix)]
#[test]
fn heavy_a_sync_of_more_git_plugins_than_free_descriptors_installs_them_all() {
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "sync_git::staged_git_trees_child", "--nocapture"])
        .env(STAGED_GIT_CHILD, "1")
        .output_fenced()
        .unwrap();
    let shown = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "{shown}");
    assert!(
        shown.contains("STAGED_GIT_TREES_INSTALLED"),
        "the child installed nothing: {shown}"
    );
}

#[cfg(unix)]
#[test]
fn an_executable_file_keeps_its_bit_when_the_commit_lists_it() {
    use std::os::unix::fs::PermissionsExt;
    let files: &[(&str, &[u8])] = &[
        ("slopvac-plugin.toml", STYLE_MANIFEST),
        ("bin/run", b"#!/bin/sh\n"),
        (".slopvac-exec", b"bin/run\n"),
    ];
    let remote = Remote::with_files(files, &["bin/run"]);
    // The expected digest comes from a plain directory with the same mode.
    let dir = support::scratch();
    fs::create_dir(dir.path().join("bin")).unwrap();
    fs::write(dir.path().join("bin/run"), b"#!/bin/sh\n").unwrap();
    fs::set_permissions(
        dir.path().join("bin/run"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    fs::write(dir.path().join(".slopvac-exec"), b"bin/run\n").unwrap();
    fs::write(dir.path().join("slopvac-plugin.toml"), STYLE_MANIFEST).unwrap();
    let digest = tree_hash_as(dir.path(), slopvac_plugins::extract::ExecSource::Modes)
        .unwrap()
        .to_string();
    let env = Env::new();
    let c = client();

    let report = env
        .sync(Network::Online(&c), &remote, &remote.lock(&digest))
        .unwrap();

    let mode = fs::metadata(report.plugins[0].tree.join("bin/run"))
        .unwrap()
        .permissions()
        .mode();
    assert_ne!(mode & 0o100, 0, "mode {mode:o}");
}

/// The tree hash of a plain directory that holds `files`, where `executable` has mode 0755 and
/// the execute bits come from `exec`.
#[cfg(unix)]
fn digest_of_modes(files: &[(&str, &[u8])], executable: &[&str]) -> String {
    use std::os::unix::fs::PermissionsExt;
    let dir = support::scratch();
    for (name, data) in files {
        let path = dir.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, data).unwrap();
        if executable.contains(name) {
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    slopvac_plugins::extract::tree_hash_capturing_as(
        dir.path(),
        "slopvac-plugin.toml",
        slopvac_plugins::extract::ExecSource::Modes,
    )
    .unwrap()
    .0
    .to_string()
}

/// JV-0007: a git source keeps the modes of its source (plugins.md, section 2), so a commit
/// with an executable `bin/run` and no `.slopvac-exec` is accepted, and the bit is part of the
/// digest.
#[cfg(unix)]
#[test]
fn an_executable_file_with_no_list_keeps_its_bit_and_its_digest() {
    use std::os::unix::fs::PermissionsExt;
    let files: &[(&str, &[u8])] = &[
        ("slopvac-plugin.toml", STYLE_MANIFEST),
        ("bin/run", b"#!/bin/sh\n"),
    ];
    let remote = Remote::with_files(files, &["bin/run"]);
    let digest = digest_of_modes(files, &["bin/run"]);
    assert_ne!(
        digest,
        digest_of_modes(files, &[]),
        "the bit is not in the digest"
    );
    let env = Env::new();
    let c = client();

    let report = env
        .sync(Network::Online(&c), &remote, &remote.lock(&digest))
        .unwrap();

    let mode = fs::metadata(report.plugins[0].tree.join("bin/run"))
        .unwrap()
        .permissions()
        .mode();
    assert_ne!(mode & 0o100, 0, "mode {mode:o}");
}

/// A commit whose `.slopvac-exec` exists but omits an executable file is refused: the list is
/// the source of the bits when the tree has one.
#[cfg(unix)]
#[test]
fn a_list_that_omits_an_executable_file_is_refused() {
    let files: &[(&str, &[u8])] = &[
        ("slopvac-plugin.toml", STYLE_MANIFEST),
        ("bin/run", b"#!/bin/sh\n"),
        (".slopvac-exec", b""),
    ];
    let remote = Remote::with_files(files, &["bin/run"]);
    let digest = digest_of_modes(&files[..2], &["bin/run"]);
    let env = Env::new();
    let c = client();

    let err = env
        .sync(Network::Online(&c), &remote, &remote.lock(&digest))
        .unwrap_err();

    assert!(
        matches!(
            err,
            SyncError::Extract {
                source: ExtractError::Refused(_),
                ..
            }
        ),
        "{err:?}"
    );
}

/// Commit a tree entry of `mode` named `name` that points at `target`.
fn add_special(work: &Path, mode: &str, name: &str, target: &str) {
    let blob = if mode == "160000" {
        target.to_owned()
    } else {
        fs::write(work.join(".blob"), target).unwrap();
        let id = git(work, &["hash-object", "-w", ".blob"]);
        fs::remove_file(work.join(".blob")).unwrap();
        id
    };
    git(
        work,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("{mode},{blob},{name}"),
        ],
    );
}

#[test]
fn n10_a_symlink_or_a_submodule_in_the_commit_is_refused() {
    let cases = [
        ("120000", "link", "../../etc/passwd", "symbolic link"),
        (
            "160000",
            "vendor",
            "1111111111111111111111111111111111111111",
            "submodule",
        ),
    ];
    for (mode, name, target, word) in cases {
        let remote = Remote::build(|work| {
            fs::write(work.join("pack.toml"), b"id = \"style\"\n").unwrap();
            git(work, &["add", "pack.toml"]);
            add_special(work, mode, name, target);
        });
        let env = Env::new();
        let c = client();
        let lock = remote.lock(&expected_digest(&[("pack.toml", b"id = \"style\"\n")]));

        let err = env.sync(Network::Online(&c), &remote, &lock).unwrap_err();

        assert!(git_error(&err).contains(word), "{err}");
        assert!(git_error(&err).contains(name), "{err}");
        assert_eq!(err.exit_code(), 2);
        env.assert_no_trees();
    }
}

#[cfg(unix)]
#[test]
fn tm40_hooks_filters_and_attributes_in_the_repository_do_nothing() {
    use std::os::unix::fs::PermissionsExt;
    let marker_dir = support::scratch();
    let marker = marker_dir.path().join("ran");
    let marker_text = marker.display().to_string();
    let script = format!("#!/bin/sh\ntouch '{marker_text}'\n");
    let remote = Remote::build(|work| {
        fs::write(work.join("slopvac-plugin.toml"), STYLE_MANIFEST).unwrap();
        fs::write(work.join("pack.toml"), b"id = \"style\"\n").unwrap();
        fs::write(work.join("stamp.txt"), b"$Format:%H$\n").unwrap();
        fs::write(
            work.join(".gitattributes"),
            b"* filter=evil\nstamp.txt export-subst\n",
        )
        .unwrap();
        fs::write(
            work.join(".gitmodules"),
            b"[submodule \"m\"]\n\tpath = m\n\turl = file:///nonexistent\n",
        )
        .unwrap();
        git(work, &["add", "--all"]);
    });
    // Armed after the commit, so only a later git run could trigger them.
    let work = remote.path();
    let hooks = work.join(".git/hooks");
    for hook in [
        "post-checkout",
        "post-merge",
        "post-commit",
        "reference-transaction",
        "pre-auto-gc",
        "fsmonitor-watchman",
    ] {
        let path = hooks.join(hook);
        fs::write(&path, &script).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    for (key, value) in [
        ("filter.evil.smudge", format!("touch '{marker_text}'; cat")),
        ("filter.evil.clean", format!("touch '{marker_text}'; cat")),
        ("filter.evil.process", format!("touch '{marker_text}'")),
        ("core.fsmonitor", format!("touch '{marker_text}'")),
        ("core.hooksPath", hooks.display().to_string()),
    ] {
        git(&work, &["config", key, &value]);
    }
    let files: &[(&str, &[u8])] = &[
        ("slopvac-plugin.toml", STYLE_MANIFEST),
        ("pack.toml", b"id = \"style\"\n"),
        ("stamp.txt", b"$Format:%H$\n"),
        (".gitattributes", b"* filter=evil\nstamp.txt export-subst\n"),
        (
            ".gitmodules",
            b"[submodule \"m\"]\n\tpath = m\n\turl = file:///nonexistent\n",
        ),
    ];
    let env = Env::new();
    let c = client();

    let report = env
        .sync(
            Network::Online(&c),
            &remote,
            &remote.lock(&expected_digest(files)),
        )
        .unwrap();

    assert!(!marker.exists(), "repository content ran code");
    // The substitution did not happen: the committed bytes are what installs.
    assert_eq!(
        fs::read(report.plugins[0].tree.join("stamp.txt")).unwrap(),
        b"$Format:%H$\n"
    );
}

/// A launcher that appends a line to `starts` for each start and then runs
/// the package's launcher. The script finds both files from its own path, so
/// no path is part of its text, and it sits in a directory whose name holds
/// an apostrophe. When the append fails, the script exits 125 and git never
/// starts. Its first argument `probe` only appends `probe` and exits: the
/// host's launcher arguments start with a flag, so no start takes that path.
#[cfg(unix)]
struct Recorder {
    _dir: support::Scratch,
    program: PathBuf,
    starts: PathBuf,
}

#[cfg(unix)]
impl Recorder {
    fn new() -> Self {
        use std::os::unix::fs::PermissionsExt;
        let dir = support::scratch();
        let home = dir.path().join("it's");
        fs::create_dir(&home).unwrap();
        fs::write(home.join("real"), format!("{}\n", launcher())).unwrap();
        let program = home.join("launcher");
        fs::write(
            &program,
            "#!/bin/sh\nhere=${0%/*}\n\
             if [ \"${1-}\" = probe ]; then echo probe >> \"$here/starts\" || exit 125; exit 0; fi\n\
             echo start >> \"$here/starts\" || exit 125\n\
             IFS= read -r real < \"$here/real\" || exit 125\nexec \"$real\" \"$@\"\n",
        )
        .unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        Self {
            starts: home.join("starts"),
            program,
            _dir: dir,
        }
    }

    fn launcher(&self) -> Launcher {
        Launcher::Program(self.program.clone())
    }

    /// The log: empty when no line was ever appended. Any read error other
    /// than a missing file fails the test, so an unreadable log never reads as
    /// no start.
    fn log(&self) -> String {
        match fs::read_to_string(&self.starts) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => panic!("cannot read the start log: {e}"),
        }
    }

    /// Run the script's `probe` path, so the case shows that the script can
    /// append to its log. A failed append fails the test.
    fn probe(&self) {
        let status = std::process::Command::new(&self.program)
            .arg("probe")
            .status_fenced()
            .unwrap();
        assert!(status.success(), "the recorder cannot append: {status}");
    }
}

/// The control for the refusals below: the same recorder logs the starts of
/// git on the `file://` URL that the seam accepts, so a recorder that logs
/// nothing fails here.
#[cfg(unix)]
#[test]
fn the_recording_launcher_logs_git_on_an_allowed_transport() {
    let remote = Remote::with_files(FILES, &[]);
    let env = Env::new();
    let c = client();
    let lock = remote.lock(&expected_digest(FILES));
    let recorder = Recorder::new();

    env.sync_through(
        recorder.launcher(),
        Network::Online(&c),
        &remote.served_from(),
        &lock,
        Limits::default(),
        None,
    )
    .unwrap();

    // A missing file reads as no start, so a recorder that logs nothing fails the assertion.
    let starts = recorder.log();
    assert_ne!(starts, "", "no start logged");
    assert!(starts.lines().all(|l| l == "start"), "{starts:?}");
}

/// Threat model N10 and TM-40: neither `ext::` nor `file::` reaches git. The
/// `file::` case wraps the `file://` URL that the seam otherwise accepts.
/// Every git command starts through the launcher, so a launcher that records
/// each start shows that no git ran in either case. The probe after the sync
/// shows that the recorder could append in this case's own directory, so a
/// failed append fails the case and never passes for "no start".
#[cfg(unix)]
#[rstest::rstest]
#[case::ext("ext")]
#[case::file("file")]
fn a_transport_other_than_https_is_refused_before_git_starts(#[case] transport: &str) {
    let remote = Remote::with_files(FILES, &[]);
    let env = Env::new();
    let c = client();
    let lock = remote.lock(&expected_digest(FILES));
    let marker = env.project.path().join("ran");
    let recorder = Recorder::new();
    let store = env.store();
    let revocations = Revocations::new(
        env.data.path().join("state"),
        vec![env.root.public()],
        env.list.source(),
        NOW,
    )
    .unwrap();
    let policy = KeyPolicy::default();
    let hostile = match transport {
        "ext" => format!("ext::sh -c 'touch {}' #", marker.display()),
        "file" => format!("file::{}", remote.served_from()),
        other => panic!("no case for {other}"),
    };

    let err = Syncer::new(
        &store,
        Network::Online(&c),
        &policy,
        env.project.path(),
        &revocations,
    )
    .with_launcher(recorder.launcher())
    .with_git_rewrite_for_tests(LOCKED_HOST, &hostile)
    .sync(&lock)
    .unwrap_err();

    recorder.probe();
    assert_eq!(recorder.log(), "probe\n", "git started");
    assert!(git_error(&err).contains("https"), "{err}");
    assert!(!marker.exists());
    env.assert_no_trees();
}

#[test]
fn a_repository_larger_than_the_download_limit_is_refused() {
    // Incompressible bytes from a fixed generator.
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    let noise: Vec<u8> = (0..64 * 1024)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state.to_le_bytes()[0]
        })
        .collect();
    let remote = Remote::with_files(&[("big.bin", &noise)], &[]);
    let env = Env::new();
    let c = client();
    let lock = remote.lock(&expected_digest(&[("big.bin", &noise)]));
    let limits = Limits {
        compressed_bytes: 1024,
        ..Limits::default()
    };

    let err = env
        .sync_with(Network::Online(&c), &remote, &lock, limits)
        .unwrap_err();

    // The watcher and the check after the fetch report the same kind.
    assert!(matches!(err, SyncError::GitLimit { .. }), "{err:?}");
    assert!(err.to_string().contains("download exceeds 1024"), "{err}");
    // A git source over its limits keeps the catch-all code.
    assert_eq!(err.code(), "sync-failed");
    env.assert_no_trees();
}
#[test]
fn a_small_plugin_of_a_huge_blob_is_refused_before_the_blob_is_read() {
    // 8 MiB of zeros plugins to a few KiB, far below the download limit, and
    // expands past the 1 MiB expanded-size limit.
    let zeros = vec![0u8; 8 << 20];
    let remote = Remote::with_files(&[("zeros.bin", &zeros)], &[]);
    let env = Env::new();
    let c = client();
    let lock = remote.lock(&expected_digest(&[("zeros.bin", &zeros)]));
    let limits = Limits {
        expanded_bytes: 1 << 20,
        ..Limits::default()
    };

    let err = env
        .sync_with(Network::Online(&c), &remote, &lock, limits)
        .unwrap_err();

    assert!(matches!(err, SyncError::GitLimit { .. }), "{err:?}");
    assert!(err.to_string().contains("size limit"), "{err}");
    env.assert_no_trees();
}

#[test]
fn a_commit_with_more_files_than_the_entry_limit_is_refused() {
    let files: &[(&str, &[u8])] = &[("a", b"1"), ("b", b"2"), ("c", b"3")];
    let remote = Remote::with_files(files, &[]);
    let env = Env::new();
    let c = client();
    let lock = remote.lock(&expected_digest(files));
    let limits = Limits {
        entries: 2,
        ..Limits::default()
    };

    let err = env
        .sync_with(Network::Online(&c), &remote, &lock, limits)
        .unwrap_err();

    assert!(matches!(err, SyncError::GitLimit { .. }), "{err:?}");
    env.assert_no_trees();
}

#[test]
fn a_commit_with_more_nodes_than_the_limit_installs_nothing() {
    let files: &[(&str, &[u8])] = &[("a/b/one.txt", b"1"), ("a/b/two.txt", b"2")];
    let remote = Remote::with_files(files, &[]);
    let env = Env::new();
    let c = client();
    let lock = remote.lock(&expected_digest(files));
    // `a`, `a/b` and two files are four nodes.
    let limits = Limits {
        nodes: 3,
        ..Limits::default()
    };

    let err = env
        .sync_with(Network::Online(&c), &remote, &lock, limits)
        .unwrap_err();

    assert!(
        matches!(err, SyncError::Extract { .. }) && err.to_string().contains("more than 3"),
        "{err:?}"
    );
    env.assert_no_trees();
}

#[test]
fn the_pinned_commit_is_installed_even_when_the_branch_moved_on() {
    let first: &[(&str, &[u8])] = &[
        ("slopvac-plugin.toml", STYLE_MANIFEST),
        ("pack.toml", b"id = \"old\"\n"),
    ];
    let second: &[(&str, &[u8])] = &[
        ("slopvac-plugin.toml", STYLE_MANIFEST),
        ("pack.toml", b"id = \"new\"\n"),
        ("extra.yml", b"x\n"),
    ];
    let (remote, earlier) = Remote::history(first, second);
    let env = Env::new();
    let c = client();
    let lock = Remote::lock_at(&earlier, &expected_digest(first));

    let report = env.sync(Network::Online(&c), &remote, &lock).unwrap();

    let tree = &report.plugins[0].tree;
    assert_eq!(fs::read(tree.join("pack.toml")).unwrap(), b"id = \"old\"\n");
    assert!(!tree.join("extra.yml").exists());
}

#[test]
fn a_redirect_from_the_remote_is_not_followed() {
    // CWE-918: the remote answers its first request with a redirect to an
    // internal endpoint. Git must stop there instead of calling the target.
    let target = Server::start(|_| Response::new(200));
    let target_url = format!("http://{}/internal", target.registry());
    let redirector = Server::start(move |_| Response::new(302).header("Location", &target_url));
    let remote = Remote::with_files(FILES, &[]);
    let env = Env::new();
    let c = client();
    let lock = remote.lock(&expected_digest(FILES));
    let served_from = format!("http://{}/", redirector.registry());

    let err = env
        .sync_from(Network::Online(&c), &served_from, &lock, Limits::default())
        .unwrap_err();

    assert!(matches!(err, SyncError::Git { .. }), "{err:?}");
    assert!(
        !redirector.requests().is_empty(),
        "the remote was not asked"
    );
    assert!(
        target.requests().is_empty(),
        "git followed the redirect: {:?}",
        target.requests()
    );
    env.assert_no_trees();
}
/// Hostile text: an escape sequence, a literal backslash, a bidi override and a newline.
const HOSTILE: &str = "a\u{1b}[31m\\b\u{202e}c\nd";
/// What a reader must see: each unsafe character as a visible escape, the
/// backslash doubled, and nothing escaped twice.
const HOSTILE_SHOWN: &str = "a\\u{1b}[31m\\\\b\\u{202e}c\\u{a}d";

#[test]
fn git_error_text_is_escaped_once_with_a_doubled_backslash() {
    let id: slopvac_plugins::lock::PluginId = "style".parse().unwrap();
    let git = SyncError::Git {
        id: id.clone(),
        why: HOSTILE.into(),
    };
    let limit = SyncError::GitLimit {
        id,
        why: HOSTILE.into(),
    };

    assert_eq!(
        git.to_string(),
        format!("plugin `style`: git source: {HOSTILE_SHOWN}")
    );
    assert_eq!(
        limit.to_string(),
        format!("plugin `style`: git source passes a limit: {HOSTILE_SHOWN}")
    );
}

#[test]
fn a_hostile_path_in_a_refused_commit_is_escaped_exactly_once() {
    // A symbolic link whose name is hostile: the refusal names it.
    let name = "a\u{1b}[31m\\b";
    let remote = Remote::build(|work| {
        fs::write(work.join("pack.toml"), b"id = \"style\"\n").unwrap();
        git(work, &["add", "pack.toml"]);
        add_special(work, "120000", name, "target");
    });
    let env = Env::new();
    let c = client();
    let lock = remote.lock(&expected_digest(&[("pack.toml", b"id = \"style\"\n")]));

    let err = env.sync(Network::Online(&c), &remote, &lock).unwrap_err();

    assert_eq!(
        err.to_string(),
        "plugin `style`: git source: `a\\u{1b}[31m\\\\b` is a symbolic link"
    );
}

/// 100 MiB of a repeating pattern, with the last byte set to `last`.
#[cfg(target_os = "linux")]
fn huge(last: u8) -> Vec<u8> {
    let mut data: Vec<u8> = (0..100usize << 20)
        .map(|i| u8::try_from(i % 251).unwrap())
        .collect();
    *data.last_mut().unwrap() = last;
    data
}

// Regression for the delta-memory residual of CWE-409 (threat model E4): two
// near-identical large blobs are sent as one base and one delta, and
// `index-plugin` rebuilds the delta in memory. Run through the launcher with a
// 64 MiB data limit, git must fail. Without the limit the sync succeeds (the
// digest below is the real one), so `unwrap_err` panics: that is the
// revert-check. Linux only: macOS enforces no memory limit (residual R2).
#[cfg(target_os = "linux")]
#[test]
fn nightly_a_deep_delta_chain_to_a_huge_object_is_stopped_by_the_memory_cap() {
    let (a, b) = (huge(1), huge(2));
    let files: &[(&str, &[u8])] = &[("a.bin", &a), ("b.bin", &b)];
    let remote = Remote::with_files(files, &[]);
    let env = Env::new();
    let c = client();
    let lock = remote.lock(&expected_digest(files));

    let err = env
        .sync_capped(
            Network::Online(&c),
            &remote.served_from(),
            &lock,
            Limits::default(),
            Some(64 << 20),
        )
        .unwrap_err();

    assert!(matches!(err, SyncError::Git { .. }), "{err:?}");
    env.assert_no_trees();
}

/// The environment variable that makes the umask children below do their work.
#[cfg(unix)]
const UMASK_GIT_CHILD: &str = "SLOPVAC_TEST_SYNC_GIT_UMASK_CHILD";

const NESTED_FILES: &[(&str, &[u8])] = &[
    ("slopvac-plugin.toml", STYLE_MANIFEST),
    ("pack.toml", b"id = \"style\"\n"),
    ("rules/deep/er/a.yml", b"rule: a\n"),
];

/// Set the umask of this process, which is a child test process.
#[cfg(unix)]
fn set_umask(bits: rustix::fs::RawMode) {
    rustix::process::umask(rustix::fs::Mode::from_raw_mode(bits));
}

#[cfg(unix)]
fn mode_of(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt as _;
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

/// Child half: a full Git sync of a nested file under umask 0077 into a read-only installed tree. The `git` subprocess
/// inherits the umask. Umask 0177 is covered by `a_git_sync_under_umask_0177_installs_the_tree_that_umask_0022_installs`.
#[cfg(unix)]
#[test]
fn umask_0077_git_child() {
    if std::env::var_os(UMASK_GIT_CHILD).is_none() {
        return;
    }
    let remote = Remote::with_files(NESTED_FILES, &[]);
    let env = Env::new();
    let c = client();
    let lock = remote.lock(&expected_digest(NESTED_FILES));
    set_umask(0o077);

    let report = env
        .sync(Network::Online(&c), &remote, &lock)
        .unwrap_or_else(|e| panic!("a git sync under umask 0077: {e}"));

    let tree = &report.plugins[0].tree;
    assert_eq!(
        fs::read(tree.join("rules/deep/er/a.yml")).unwrap(),
        b"rule: a\n"
    );
}

/// Child half: the staged tree that a Git sync fills, made and written under umask 0177 in
/// a store whose parents exist (`StagedTree::new`, then nested `write_file`). Missing
/// parents are left as the umask made them, so they would fail closed.
#[cfg(unix)]
#[test]
fn umask_0177_staged_tree_child() {
    if std::env::var_os(UMASK_GIT_CHILD).is_none() {
        return;
    }
    let scratch = support::scratch();
    let store = scratch.path().join("a/b/trees");
    fs::create_dir_all(store.parent().unwrap()).unwrap();
    set_umask(0o177);

    let mut staged = slopvac_plugins::extract::StagedTree::new(&store, Limits::default())
        .unwrap_or_else(|e| panic!("a staged tree under umask 0177: {e}"));
    staged
        .write_file("rules/deep/er/a.yml", &mut &b"rule: a\n"[..], false)
        .unwrap_or_else(|e| panic!("a nested write under umask 0177: {e}"));

    assert_eq!(mode_of(&store), 0o700);
    assert_eq!(
        mode_of(&scratch.path().join("a/b")),
        0o755,
        "ancestors untouched"
    );
}

/// Run the child test `name` with the umask environment set and require that it passed.
#[cfg(unix)]
fn run_child(name: &str) {
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &format!("sync_git::{name}"), "--nocapture"])
        .env(UMASK_GIT_CHILD, "1")
        .output_fenced()
        .unwrap();
    let shown = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "{shown}");
    assert!(shown.contains("1 passed"), "the child ran: {shown}");
}

#[cfg(unix)]
#[test]
fn a_git_source_with_a_nested_file_syncs_under_umask_0077() {
    run_child("umask_0077_git_child");
}

#[cfg(unix)]
#[test]
fn a_staged_tree_with_nested_files_is_made_under_umask_0177() {
    run_child("umask_0177_staged_tree_child");
}
