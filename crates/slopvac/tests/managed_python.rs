//! A managed-Python plugin through every `plugins` command a user runs, and `lint` (threat model
//! section 6.6, plugins.md section 2): `sync` builds the environment from the plugin's
//! `pylock.toml` and its wheels, offline, `plugins trust` verifies it, and `lint` runs the plugin
//! with the environment's interpreter.
//!
//! The live tests build a pack around the Python SDK of `packages/slopvac-plugin` as installed in
//! the repository's uv environment, with its native module, as a wheel the pack ships. They
//! need uv and that environment, skip without them, and fail instead of skipping when
//! `SLOPVAC_PYENV_LIVE` is set. Each builds an environment with uv, which takes over a second, so
//! they run in the `ci` profile (nightly, merge queue and release candidates), not on pull
//! requests (`.config/nextest.toml`). The pull-request case that the wiring exists needs no uv:
//! a sync without one fails closed.
#![cfg(unix)]
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    clippy::print_stderr,
    reason = "test code: a panic is a failed test, and a skip says why on the test output"
)]

#[path = "../../slopvac-plugins/tests/wheel_fixture/mod.rs"]
mod wheel_fixture;

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command as StdCommand, Output};

use serde_json::Value;
use sha2::{Digest as _, Sha256};
use snapbox::cmd::{Command, cargo_bin};

/// The wheel the pack ships, as `pylock.toml` locks it.
const WHEEL: &str = "wheels/slopvac_plugin-0.2.0-py3-none-any.whl";

/// The interpreter request of the pack. The SDK needs 3.11 or later.
const PYTHON: &str = "3.12";

/// The category the pack provides: one rule that finds [`WORD`]. A lint run loads it only when
/// the trust answer for the plugin's managed launch is trusted.
const CATEGORY: &str = r#"{"schema_version":3,"id":"c","title":"T","description":"D","rules":[{"id":"hit","name":"N","message":"Found {match}.","severity":"warning","match":{"kind":"tokens","tokens":["zorbleflux"]},"citation":{"source":"s"}}]}"#;

/// A reporter built on the SDK: it renders which interpreter ran it and the rules that found
/// something, as JSON.
const PLUGIN: &str = r#"import json
import sys

from slopvac_plugin import Context, Plugin, Rendered

plugin = Plugin("acme", "1.0.0")


@plugin.reporter("where")
def where(report: dict, options: dict, ctx: Context) -> Rendered:
    return Rendered(json.dumps({
        "prefix": sys.prefix,
        "isolated": sys.flags.isolated,
        "schema_version": report["schema_version"],
        "rules": sorted(
            f["rule_id"] for d in report["documents"] for f in d["findings"]
        ),
    }))


if __name__ == "__main__":
    plugin.run()
"#;

/// The manifest of the pack.
const MANIFEST: &str = "schema_version = 3\nid = \"acme\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
     kind = \"code\"\n[provides]\ncategories = [\"categories/c.json\"]\n[plugin]\nruntime = \"python\"\npython = \"3.12\"\n\
     command = \"plugin.py\"\nnetwork = false\n\
     hooks = [{ kind = \"reporter\", id = \"where\" }]\n\
     features = { required = [], optional = [] }\n";

/// uv for the live tests, or `None` to skip. `SLOPVAC_PYENV_LIVE` turns a skip into a failure.
fn live_uv() -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let found = std::env::split_paths(&path)
        .map(|d| d.join("uv"))
        .find(|p| p.is_file());
    skip_unless(found, "no uv on PATH")
}

fn skip_unless<T>(found: Option<T>, why: &str) -> Option<T> {
    if found.is_none() {
        assert!(
            std::env::var_os("SLOPVAC_PYENV_LIVE").is_none(),
            "SLOPVAC_PYENV_LIVE is set and {why}"
        );
        eprintln!("skipped: {why}");
    }
    found
}

/// The directory of the installed SDK package, `slopvac_plugin`, with its native module, from
/// the repository's uv environment (the nextest setup script `build-plugin-py-env` builds it).
fn installed_sdk(uv: &Path) -> Option<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let probe = "import os, slopvac_plugin._core as c; print(os.path.dirname(c.__file__))";
    let venv = root.join(".venv/bin/python");
    let out = if std::env::var_os("CI").is_some() {
        StdCommand::new(&venv).args(["-c", probe]).output().ok()
    } else {
        StdCommand::new(uv)
            .args(["run", "-q", "--locked", "--extra", "dev", "--all-packages"])
            .args(["python", "-c", probe])
            .current_dir(&root)
            .output()
            .ok()
    };
    let out = out.filter(|o| o.status.success());
    skip_unless(out, "no uv environment with the SDK's native module")
        .map(|o| PathBuf::from(String::from_utf8(o.stdout).unwrap().trim()))
}

/// Where uv keeps its managed interpreters, with one for [`PYTHON`] in it. Installing one is
/// test setup and may download; the commands under test run offline.
fn managed_pythons(uv: &Path) -> PathBuf {
    let out = StdCommand::new(uv)
        .args(["python", "dir"])
        .output()
        .unwrap();
    assert!(out.status.success(), "uv python dir failed");
    let dir = PathBuf::from(String::from_utf8(out.stdout).unwrap().trim());
    let installed = StdCommand::new(uv)
        .env("UV_PYTHON_INSTALL_DIR", &dir)
        .args(["python", "install", PYTHON])
        .output()
        .unwrap();
    assert!(
        installed.status.success(),
        "uv python install {PYTHON}: {}",
        String::from_utf8_lossy(&installed.stderr)
    );
    dir
}

/// Every file under `dir`, relative to it, without byte-code caches.
fn files(dir: &Path, rel: &str, out: &mut Vec<(String, Vec<u8>)>) {
    let mut entries: Vec<_> = fs::read_dir(dir).unwrap().map(|e| e.unwrap()).collect();
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        let name = entry.file_name().into_string().unwrap();
        if name == "__pycache__" {
            continue;
        }
        let rel = format!("{rel}/{name}");
        if entry.file_type().unwrap().is_dir() {
            files(&entry.path(), &rel, out);
        } else {
            out.push((rel, fs::read(entry.path()).unwrap()));
        }
    }
}

/// A wheel of the installed SDK: the package as installed, native module included, and the
/// metadata a wheel needs.
fn sdk_wheel(sdk: &Path) -> Vec<u8> {
    let mut entries = Vec::new();
    files(sdk, "slopvac_plugin", &mut entries);
    let info = "slopvac_plugin-0.2.0.dist-info";
    entries.push((
        format!("{info}/METADATA"),
        b"Metadata-Version: 2.1\nName: slopvac-plugin\nVersion: 0.2.0\n".to_vec(),
    ));
    entries.push((
        format!("{info}/WHEEL"),
        b"Wheel-Version: 1.0\nGenerator: managed_python test\nRoot-Is-Purelib: false\nTag: py3-none-any\n"
            .to_vec(),
    ));
    let mut record = String::new();
    for (name, _) in &entries {
        record.push_str(name);
        record.push_str(",,\n");
    }
    record.push_str(info);
    record.push_str("/RECORD,,\n");
    entries.push((format!("{info}/RECORD"), record.into_bytes()));
    let borrowed: Vec<(&str, &[u8])> = entries
        .iter()
        .map(|(n, d)| (n.as_str(), d.as_slice()))
        .collect();
    wheel_fixture::zip_with(&borrowed, None)
}

fn hex_sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .fold(String::new(), |mut hex, b| {
            use std::fmt::Write as _;
            write!(hex, "{b:02x}").unwrap();
            hex
        })
}

/// The `pylock.toml` that locks [`WHEEL`] with the sha256 `sha`.
fn pylock(sha: &str) -> String {
    format!(
        "lock-version = \"1.0\"\ncreated-by = \"managed_python test\"\n\n[[packages]]\n\
         name = \"slopvac-plugin\"\nversion = \"0.2.0\"\n\n[[packages.wheels]]\n\
         path = \"{WHEEL}\"\nhashes = {{ sha256 = \"{sha}\" }}\n"
    )
}

/// A temporary directory that removes itself although an environment build sealed directories
/// below it read-only (`0555`), which [`tempfile::TempDir`] alone cannot remove. On drop, during
/// a panic too, it gives every directory below it its owner's write and search bits back, never
/// through a symlink, and then the `TempDir` removes the tree.
struct Scratch(tempfile::TempDir);

impl Scratch {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    fn path(&self) -> &Path {
        self.0.path()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        unseal(self.0.path());
    }
}

/// Makes `dir` and every directory below it writable by its owner. A symlink is never followed:
/// the entry type comes from the directory listing, and `dir` itself from `symlink_metadata`.
fn unseal(dir: &Path) {
    let Ok(meta) = fs::symlink_metadata(dir) else {
        return;
    };
    if !meta.file_type().is_dir() {
        return;
    }
    let mode = meta.permissions().mode() | 0o700;
    let _ = fs::set_permissions(dir, fs::Permissions::from_mode(mode));
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            unseal(&entry.path());
        }
    }
}

/// A project with the pack `acme` in `plugins/acme`, not yet added, and per-user directories of
/// its own.
struct World {
    dir: Scratch,
    /// `PATH` of every run.
    path: String,
    /// `UV_PYTHON_INSTALL_DIR` of every run, when set.
    pythons: Option<PathBuf>,
}

/// How the pack's lock and wheels differ from a good pack.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Pack {
    Good,
    /// The lock pins another sha256 than the wheel's.
    HashMismatch,
    /// The lock names a wheel that the pack does not ship.
    MissingWheel,
}

impl World {
    fn new(wheel: &[u8], pack: Pack, path: String, pythons: Option<PathBuf>) -> Self {
        let world = Self {
            dir: Scratch::new(),
            path,
            pythons,
        };
        let plugin = world.project().join("plugins/acme");
        fs::create_dir_all(plugin.join("wheels")).unwrap();
        fs::create_dir_all(plugin.join("categories")).unwrap();
        fs::write(plugin.join("categories/c.json"), CATEGORY).unwrap();
        fs::write(
            world.project().join("notes.md"),
            "# Notes\n\nThe zorbleflux sat.\n",
        )
        .unwrap();
        fs::write(
            world.project().join("slopvac.toml"),
            "schema_version = 3\n\n[hooks]\nreporters = [\"acme:where\"]\n",
        )
        .unwrap();
        fs::write(plugin.join("slopvac-plugin.toml"), MANIFEST).unwrap();
        fs::write(plugin.join("plugin.py"), PLUGIN).unwrap();
        let sha = match pack {
            Pack::HashMismatch => "0".repeat(64),
            Pack::Good | Pack::MissingWheel => hex_sha256(wheel),
        };
        if pack != Pack::MissingWheel {
            fs::write(plugin.join(WHEEL), wheel).unwrap();
        }
        fs::write(plugin.join("pylock.toml"), pylock(&sha)).unwrap();
        world
    }

    fn project(&self) -> PathBuf {
        self.dir.path().join("project")
    }

    fn data(&self) -> PathBuf {
        self.dir.path().join("home/data")
    }

    /// The binary, offline, in the project, with per-user directories of the world's own.
    fn slopvac(&self, args: &[&str]) -> Output {
        let home = self.dir.path().join("home");
        let mut cmd = Command::new(cargo_bin!("slopvac"))
            .current_dir(self.project())
            .env("SLOPVAC_NO_UPDATE_CHECK", "1")
            .env("HOME", &home)
            .env("PATH", &self.path)
            .env("XDG_CACHE_HOME", home.join("cache"))
            .env("XDG_CONFIG_HOME", home.join("config"))
            .env("XDG_DATA_HOME", self.data())
            .env("XDG_STATE_HOME", home.join("state"))
            .env("NO_COLOR", "1");
        for var in [
            "SLOPVAC_OFFLINE",
            "SLOPVAC_LOG",
            "SLOPVAC_CACHE_DIR",
            "SLOPVAC_TRUST",
            "CI",
            "UV_PYTHON_INSTALL_DIR",
        ] {
            cmd = cmd.env_remove(var);
        }
        if let Some(dir) = &self.pythons {
            cmd = cmd.env("UV_PYTHON_INSTALL_DIR", dir);
        }
        cmd.arg("--offline").args(args).output().unwrap()
    }

    /// `plugins add acme` from the project directory, as JSON.
    fn add(&self) -> Output {
        self.slopvac(&[
            "plugins",
            "add",
            "acme",
            "--source",
            "plugins/acme",
            "--json",
        ])
    }
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn json(out: &Output) -> Value {
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "stdout is not JSON ({e}): {:?}\n{}",
            String::from_utf8_lossy(&out.stdout),
            stderr(out)
        )
    })
}

/// The `error.code` of a failed JSON run, which exited 2.
fn failed_with(out: &Output) -> String {
    failure(out).0
}

/// The `error.code` and `error.message` of a failed JSON run, which exited 2.
fn failure(out: &Output) -> (String, String) {
    assert_eq!(out.status.code(), Some(2), "{}", stderr(out));
    let doc = json(out);
    assert!(doc.get("result").is_none(), "{doc}");
    let text = |key: &str| doc["error"][key].as_str().unwrap_or_default().to_owned();
    (text("code"), text("message"))
}

/// The live world: the SDK's wheel in a pack, uv on `PATH`, and its managed interpreters.
fn live(pack: Pack) -> Option<World> {
    let uv = live_uv()?;
    let sdk = installed_sdk(&uv)?;
    let pythons = managed_pythons(&uv);
    let path = std::env::var("PATH").unwrap();
    Some(World::new(&sdk_wheel(&sdk), pack, path, Some(pythons)))
}

/// `add`, `sync`, `trust` and `lint`, offline: sync builds the environment from the lock and the
/// wheel, trust verifies it, and lint loads the plugin's rules and runs its reporter with the
/// environment's interpreter, in isolated mode.
#[test]
fn live_add_sync_trust_and_lint_run_the_sdk_plugin_in_its_managed_environment() {
    let Some(world) = live(Pack::Good) else {
        return;
    };

    let added = world.add();
    assert_eq!(added.status.code(), Some(0), "{}", stderr(&added));
    assert_eq!(json(&added)["command"], "add");
    let synced = world.slopvac(&["plugins", "sync", "--json"]);
    assert_eq!(synced.status.code(), Some(0), "{}", stderr(&synced));
    assert_eq!(json(&synced)["result"]["plugins"][0]["id"], "acme");
    let trusted = world.slopvac(&["plugins", "trust", "acme"]);
    assert_eq!(trusted.status.code(), Some(0), "{}", stderr(&trusted));
    let linted = world.slopvac(&["lint", "--format", "plugin:acme:where", "notes.md"]);

    assert_eq!(linted.status.code(), Some(0), "{}", stderr(&linted));
    let rendered = json(&linted);
    assert_eq!(rendered["isolated"], 1, "{rendered}");
    assert_eq!(
        rendered["rules"],
        serde_json::json!(["acme:c.hit"]),
        "{rendered}"
    );
    let prefix = PathBuf::from(rendered["prefix"].as_str().unwrap());
    let data = fs::canonicalize(world.data()).unwrap();
    assert!(
        fs::canonicalize(&prefix).unwrap().starts_with(&data),
        "the plugin ran outside the managed environment: {}",
        prefix.display()
    );
}

/// A lock whose sha256 is not the shipped wheel's, and a lock that names a wheel the pack does
/// not ship: sync builds nothing and fails, and the plugin can then be neither trusted nor run.
#[rstest::rstest]
#[case::hash_mismatch(Pack::HashMismatch)]
#[case::missing_wheel(Pack::MissingWheel)]
fn live_a_pack_whose_wheels_do_not_match_its_lock_fails_closed(#[case] pack: Pack) {
    let Some(world) = live(pack) else {
        return;
    };

    assert_eq!(failed_with(&world.add()), "sync-failed");
    assert_eq!(
        failed_with(&world.slopvac(&["plugins", "sync", "--json"])),
        "sync-failed"
    );
    let trusted = world.slopvac(&["plugins", "trust", "acme"]);
    assert_eq!(trusted.status.code(), Some(2), "{}", stderr(&trusted));
    let linted = world.slopvac(&["lint", "--format", "plugin:acme:where", "notes.md"]);
    assert_eq!(linted.status.code(), Some(2), "{}", stderr(&linted));
    assert_eq!(linted.stdout, b"");
}

/// A wheel that installs one empty module, for the cases that need no SDK.
fn small_wheel() -> Vec<u8> {
    let module = tempfile::tempdir().unwrap();
    fs::write(module.path().join("__init__.py"), "").unwrap();
    sdk_wheel(module.path())
}

/// A world with a valid pack and wheel and no uv on `PATH`, with `pythons` as
/// `UV_PYTHON_INSTALL_DIR`, made from the world's directory.
fn without_uv(pythons: impl FnOnce(&Path) -> Option<PathBuf>) -> (World, tempfile::TempDir) {
    let empty = tempfile::tempdir().unwrap();
    let mut world = World::new(
        &small_wheel(),
        Pack::Good,
        empty.path().display().to_string(),
        None,
    );
    world.pythons = pythons(world.dir.path());
    (world, empty)
}

/// Whether a plugin store below the world's data directory holds an installed tree: a
/// non-empty `trees` directory anywhere below it.
fn has_trees(world: &World) -> bool {
    fn walk(dir: &Path) -> bool {
        fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .any(|entry| {
                let path = entry.path();
                entry.file_type().is_ok_and(|t| t.is_dir())
                    && ((entry.file_name() == "trees"
                        && fs::read_dir(&path).is_ok_and(|mut e| e.next().is_some()))
                        || walk(&path))
            })
    }
    walk(&world.data())
}

/// The pull-request case: with no uv on `PATH`, `add` and `sync` cannot build the environment
/// that the pack's manifest asks for. Each fails with the code of that cause and its install
/// hint, instead of installing a plugin that cannot run.
#[test]
fn sync_without_uv_fails_closed_for_a_python_pack() {
    let (world, _empty) = without_uv(|_| None);

    for out in [world.add(), world.slopvac(&["plugins", "sync", "--json"])] {
        let (code, message) = failure(&out);
        assert_eq!(code, "plugins-pyenv-uv-not-found", "{message}");
        assert!(message.contains("plugin `acme`"), "{message}");
        assert!(message.contains("install uv"), "{message}");
    }
    assert!(!has_trees(&world), "a tree was installed");
}

/// uv's interpreter directory is refused before anything runs when it resolves inside the
/// project or its checkout, or when others can change it or a directory above it (threat model
/// Y6). No uv is on `PATH`, so a directory that passed would fail with
/// `plugins-pyenv-uv-not-found` instead.
#[rstest::rstest]
#[case::inside_the_project(|root: &Path| mkdir(&root.join("project/.pythons"), 0o700))]
#[case::inside_the_checkout(|root: &Path| {
    mkdir(&root.join(".git"), 0o700);
    mkdir(&root.join("pythons"), 0o700)
})]
#[case::a_link_into_the_project(|root: &Path| {
    let target = mkdir(&root.join("project/.pythons"), 0o700);
    std::os::unix::fs::symlink(target, root.join("link")).unwrap();
    root.join("link")
})]
#[case::group_writable(|root: &Path| mkdir(&root.join("pythons"), 0o770))]
#[case::other_writable(|root: &Path| mkdir(&root.join("pythons"), 0o707))]
#[case::a_writable_ancestor(|root: &Path| {
    mkdir(&root.join("open"), 0o777);
    mkdir(&root.join("open/pythons"), 0o700)
})]
#[case::missing_under_a_writable_ancestor(|root: &Path| {
    mkdir(&root.join("open"), 0o777);
    root.join("open/not/yet")
})]
fn an_unsafe_interpreter_directory_is_refused_before_anything_runs(
    #[case] pythons: fn(&Path) -> PathBuf,
) {
    let (world, _empty) = without_uv(|root| Some(pythons(root)));

    for out in [world.add(), world.slopvac(&["plugins", "sync", "--json"])] {
        let (code, message) = failure(&out);
        assert_eq!(code, "plugins-pyenv-python-dir-untrusted", "{message}");
        assert!(message.contains("UV_PYTHON_INSTALL_DIR"), "{message}");
    }
    assert!(!has_trees(&world), "a tree was installed");
}

/// `path` as a new directory with `mode`.
fn mkdir(path: &Path, mode: u32) -> PathBuf {
    fs::create_dir_all(path).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    path.to_path_buf()
}

/// The cleanup guard removes a tree whose directories are sealed `0555`, also when the test
/// panics, and changes nothing through a symlink that points out of the tree.
#[test]
fn a_sealed_scratch_tree_is_removed_even_after_a_panic() {
    let outside = tempfile::tempdir().unwrap();
    let kept = mkdir(&outside.path().join("kept"), 0o555);
    let mut root = PathBuf::new();
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let scratch = Scratch::new();
        root = scratch.path().to_path_buf();
        let sealed = root.join("env/lib");
        fs::create_dir_all(&sealed).unwrap();
        fs::write(sealed.join("module.py"), "").unwrap();
        std::os::unix::fs::symlink(&kept, root.join("env/link")).unwrap();
        for dir in [&sealed, &root.join("env")] {
            fs::set_permissions(dir, fs::Permissions::from_mode(0o555)).unwrap();
        }
        panic!("a failed test");
    }));

    assert!(panicked.is_err());
    assert!(!root.exists(), "the sealed tree was left behind");
    let mode = fs::metadata(&kept).unwrap().permissions().mode() & 0o777;
    fs::set_permissions(&kept, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        mode, 0o555,
        "the guard changed a directory through a symlink"
    );
}
