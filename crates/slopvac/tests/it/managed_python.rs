//! A managed-Python plugin through every `plugins` command a user runs, and `lint` (threat model
//! section 6.6, plugins.md section 2): `sync` builds the environment from the plugin's
//! `pylock.toml` and its wheels, offline, `plugins trust` verifies it, and `lint` runs the plugin
//! with the environment's interpreter.
//!
//! The live test builds a plugin around the Python SDK of `packages/slopvac-plugin` as installed in
//! the repository's uv environment, with its native module, as a wheel the plugin ships. It needs
//! uv and that environment, skips without them, and fails instead of skipping when
//! `SLOPVAC_PYENV_LIVE` is set. It builds an environment with uv, which takes over a second, so
//! it runs in the `ci` profile (nightly, merge queue and release candidates), not on pull
//! requests (`.config/nextest.toml`). The pull-request cases need no uv: a sync without one fails
//! closed, and the interpreter directory is judged before uv is looked for. A wheel that does not
//! match its lock is refused at the sync boundary, before the installer runs, in the `sync`
//! tests of `slopvac-plugins` (`python::a_wheel_that_does_not_match_the_lock_is_refused_before_the_installer_runs`).
#![cfg(unix)]
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    clippy::print_stderr,
    reason = "test code: a panic is a failed test, and a skip says why on the test output"
)]

use crate::wheel_fixture;
use slopvac_fs::fork_fence::FencedCommand as _;

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command as StdCommand, Output};

use serde_json::Value;
use sha2::{Digest as _, Sha256};
use snapbox::cmd::{Command, cargo_bin};

/// The wheel the plugin ships, as `pylock.toml` locks it.
const WHEEL: &str = "wheels/slopvac_plugin-0.2.0-py3-none-any.whl";

/// The interpreter request of the plugin. The SDK needs 3.11 or later.
const PYTHON: &str = "3.12";

/// The category the plugin provides: one rule that finds [`WORD`]. A lint run loads it only when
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

/// The manifest of the plugin.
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
        StdCommand::new(&venv)
            .args(["-c", probe])
            .output_fenced()
            .ok()
    } else {
        StdCommand::new(uv)
            .args(["run", "-q", "--locked", "--extra", "dev", "--all-packages"])
            .args(["python", "-c", probe])
            .current_dir(&root)
            .output_fenced()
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
        .output_fenced()
        .unwrap();
    assert!(out.status.success(), "uv python dir failed");
    let dir = PathBuf::from(String::from_utf8(out.stdout).unwrap().trim());
    let installed = StdCommand::new(uv)
        .env("UV_PYTHON_INSTALL_DIR", &dir)
        .args(["python", "install", PYTHON])
        .output_fenced()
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

/// A project with the plugin `acme` in `plugins/acme`, not yet added, and per-user directories of
/// its own.
struct World {
    dir: Scratch,
    /// `PATH` of every run.
    path: String,
    /// `UV_PYTHON_INSTALL_DIR` of every run, when set.
    pythons: Option<PathBuf>,
}

impl World {
    fn new(wheel: &[u8], path: String, pythons: Option<PathBuf>) -> Self {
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
        fs::write(plugin.join(WHEEL), wheel).unwrap();
        fs::write(plugin.join("pylock.toml"), pylock(&hex_sha256(wheel))).unwrap();
        world
    }

    fn project(&self) -> PathBuf {
        self.dir.path().join("project")
    }

    fn data(&self) -> PathBuf {
        self.dir.path().join("home/data")
    }

    /// Makes `uv` the uv that the world's runs find, unless they already find a trusted one.
    /// slopvac takes uv only from a trusted `PATH` directory (threat model section 6.6), the
    /// first that holds one, judged by [`slopvac_fs::find_trusted`] over the whole `PATH`, the
    /// lookup that the product runs. When that lookup finds a uv, `PATH` stays as it is, so a
    /// launcher that needs the files beside it still finds them. Otherwise `uv` is copied into
    /// `bin` of the world, a directory only the current user can write, first on `PATH`:
    /// `setup-uv` on a GitHub-hosted runner installs a standalone uv below
    /// `/opt/hostedtoolcache`, which is world-writable and not sticky, so slopvac rightly refuses
    /// it there. A link would not do: the lookup follows it back to the refused directory.
    fn use_uv(&mut self, uv: &Path) {
        if slopvac_fs::find_trusted("uv", Some(self.path.as_ref()), &self.project()).is_some() {
            return;
        }
        let bin = self.dir.path().join("bin");
        fs::create_dir(&bin).unwrap();
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o700)).unwrap();
        let staged = bin.join("uv");
        fs::copy(uv, &staged).unwrap();
        fs::set_permissions(&staged, fs::Permissions::from_mode(0o700)).unwrap();
        self.prepend_path(bin);
    }

    /// A `uv` shell wrapper that runs `uv-real` from its own directory, both in `wrapped` of the
    /// world, a directory only the current user can write, first on the world's `PATH`.
    /// `uv-real` runs `uv` by its path, so it works for a launcher such as a mise shim, which
    /// reads its own name, as for uv itself. The wrapper's path.
    fn wrap_uv(&mut self, uv: &Path) -> PathBuf {
        let dir = self.dir.path().join("wrapped");
        fs::create_dir(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        let uv = uv.to_str().unwrap();
        assert!(!uv.contains('\''), "uv's path has a quote: {uv}");
        for (name, script) in [
            ("uv-real", format!("#!/bin/sh\nexec '{uv}' \"$@\"\n")),
            (
                "uv",
                "#!/bin/sh\nexec \"${0%/*}/uv-real\" \"$@\"\n".to_owned(),
            ),
        ] {
            fs::write(dir.join(name), script).unwrap();
            fs::set_permissions(dir.join(name), fs::Permissions::from_mode(0o700)).unwrap();
        }
        self.prepend_path(dir.clone());
        dir.join("uv")
    }

    /// Puts `dir` first on the world's `PATH`.
    fn prepend_path(&mut self, dir: PathBuf) {
        let path =
            std::env::join_paths(std::iter::once(dir).chain(std::env::split_paths(&self.path)))
                .unwrap();
        self.path = path.into_string().unwrap();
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

/// The `error.code` and `error.message` of a failed JSON run, which exited 2.
fn failure(out: &Output) -> (String, String) {
    assert_eq!(out.status.code(), Some(2), "{}", stderr(out));
    let doc = json(out);
    assert!(doc.get("result").is_none(), "{doc}");
    let text = |key: &str| doc["error"][key].as_str().unwrap_or_default().to_owned();
    (text("code"), text("message"))
}

/// The live world: the SDK's wheel in a plugin, uv in a trusted `PATH` directory, and its managed
/// interpreters.
fn live() -> Option<World> {
    let uv = live_uv()?;
    let mut world = live_without_uv(&uv)?;
    world.use_uv(&uv);
    Some(world)
}

/// The live world with the caller's `PATH` as it is: `uv` builds the SDK's wheel and installs
/// the managed interpreter, and the caller decides which uv the runs find.
fn live_without_uv(uv: &Path) -> Option<World> {
    let sdk = installed_sdk(uv)?;
    let pythons = managed_pythons(uv);
    let path = std::env::var("PATH").unwrap();
    Some(World::new(&sdk_wheel(&sdk), path, Some(pythons)))
}

/// `add`, `sync`, `trust` and `lint` in `world`, each of which must succeed, and the reporter
/// must run with the interpreter of the environment below the world's data directory.
fn assert_the_plugin_runs_in_its_managed_environment(world: &World) {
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

/// `add`, `sync`, `trust` and `lint`, offline: sync builds the environment from the lock and the
/// wheel, trust verifies it, and lint loads the plugin's rules and runs its reporter with the
/// environment's interpreter, in isolated mode.
#[test]
fn nightly_live_add_sync_trust_and_lint_run_the_sdk_plugin_in_its_managed_environment() {
    let Some(world) = live() else {
        return;
    };

    assert_the_plugin_runs_in_its_managed_environment(&world);
}

/// The plugin directory edited after `sync` and `trust`, with neither run again: its tree has no
/// environment, so no trust covers its launch, and the reporter's route refuses it with
/// `plugin-untrusted`, exit 2, before anything spawns (plugins.md, section 8). The plugin lists
/// no data file here, so the synced-plugin load does not refuse it first.
#[test]
fn nightly_live_a_plugin_edited_after_trust_is_refused_as_untrusted_before_it_spawns() {
    let Some(world) = live() else {
        return;
    };
    let plugin = world.project().join("plugins/acme");
    fs::write(
        plugin.join("slopvac-plugin.toml"),
        MANIFEST.replace("[provides]\ncategories = [\"categories/c.json\"]\n", ""),
    )
    .unwrap();
    for args in [
        &["plugins", "add", "acme", "--source", "plugins/acme"][..],
        &["plugins", "sync"],
        &["plugins", "trust", "acme"],
    ] {
        let out = world.slopvac(args);
        assert_eq!(out.status.code(), Some(0), "{args:?}: {}", stderr(&out));
    }
    let mut source = fs::read_to_string(plugin.join("plugin.py")).unwrap();
    source.push_str("\n# local identity changed\n");
    fs::write(plugin.join("plugin.py"), source).unwrap();

    let linted = world.slopvac(&["lint", "--format", "plugin:acme:where", "notes.md"]);

    let text = stderr(&linted);
    assert_eq!(linted.status.code(), Some(2), "{text}");
    let codes: Vec<&str> = text
        .lines()
        .filter_map(|l| l.strip_prefix("error[")?.split_once(']').map(|(c, _)| c))
        .collect();
    assert_eq!(codes, ["plugin-untrusted"], "{text}");
    assert!(linted.stdout.is_empty(), "the reporter rendered");
}

/// A uv that slopvac already trusts runs from where it is installed, so a launcher that needs
/// the files beside it keeps working: here a `uv` wrapper that runs `uv-real` from its own
/// directory, first on `PATH` in a directory only the current user can write.
#[test]
fn nightly_live_a_trusted_uv_wrapper_runs_from_its_own_directory() {
    let Some(uv) = live_uv() else {
        return;
    };
    let Some(mut world) = live_without_uv(&uv) else {
        return;
    };
    let wrapper = world.wrap_uv(&uv);
    assert_eq!(
        slopvac_fs::find_trusted("uv", Some(world.path.as_ref()), &world.project()),
        Some(fs::canonicalize(&wrapper).unwrap()),
        "the wrapper is not the uv that slopvac picks"
    );

    world.use_uv(&wrapper);

    assert_the_plugin_runs_in_its_managed_environment(&world);
}

/// The layout of `setup-uv` on a GitHub-hosted runner: the only uv on `PATH` is a standalone
/// executable in a directory that others can write and that is not sticky. slopvac refuses it
/// there, so the fixture copies it into a directory only the current user can write, and the
/// plugin runs in its managed environment.
#[test]
fn nightly_live_a_uv_in_a_world_writable_directory_is_copied_to_a_trusted_one() {
    let Some(uv) = live_uv() else {
        return;
    };
    let Some(mut world) = live_without_uv(&uv) else {
        return;
    };
    let open = mkdir(&world.dir.path().join("toolcache"), 0o777);
    let cached = open.join("uv");
    fs::copy(&uv, &cached).unwrap();
    fs::set_permissions(&cached, fs::Permissions::from_mode(0o755)).unwrap();
    let others = std::env::split_paths(&world.path).filter(|dir| !dir.join("uv").exists());
    let path = std::env::join_paths(std::iter::once(open).chain(others)).unwrap();
    world.path = path.into_string().unwrap();
    assert_eq!(
        slopvac_fs::find_trusted("uv", Some(world.path.as_ref()), &world.project()),
        None,
        "a uv on PATH is trusted, so the layout is not the hosted one"
    );

    world.use_uv(&cached);

    assert_the_plugin_runs_in_its_managed_environment(&world);
}

/// A refused uv first on `PATH` and a trusted uv later: slopvac takes the later one, so the
/// fixture keeps `PATH` as it is and copies nothing, and the trusted uv stays the one selected.
#[test]
fn a_trusted_uv_later_on_path_stays_selected_over_a_refused_first_one() {
    let empty = tempfile::tempdir().unwrap();
    let mut world = World::new(&small_wheel(), empty.path().display().to_string(), None);
    let open = mkdir(&world.dir.path().join("toolcache"), 0o777);
    let private = mkdir(&world.dir.path().join("private"), 0o700);
    for (dir, mode) in [(&open, 0o755), (&private, 0o700)] {
        fs::write(dir.join("uv"), "#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(dir.join("uv"), fs::Permissions::from_mode(mode)).unwrap();
    }
    let path = std::env::join_paths([&open, &private]).unwrap();
    world.path = path.into_string().unwrap();
    let before = world.path.clone();
    let trusted = Some(fs::canonicalize(private.join("uv")).unwrap());
    assert_eq!(
        slopvac_fs::find_trusted("uv", Some(world.path.as_ref()), &world.project()),
        trusted,
        "the later uv is not the one slopvac picks"
    );

    world.use_uv(&open.join("uv"));

    assert_eq!(world.path, before, "the fixture changed PATH");
    assert!(
        !world.dir.path().join("bin").exists(),
        "the fixture staged a uv"
    );
    assert_eq!(
        slopvac_fs::find_trusted("uv", Some(world.path.as_ref()), &world.project()),
        trusted,
        "the trusted uv is no longer the one slopvac picks"
    );
}

/// A wheel that installs one empty module, for the cases that need no SDK.
fn small_wheel() -> Vec<u8> {
    let module = tempfile::tempdir().unwrap();
    fs::write(module.path().join("__init__.py"), "").unwrap();
    sdk_wheel(module.path())
}

/// A world with a valid plugin and wheel and no uv on `PATH`, with `pythons` as
/// `UV_PYTHON_INSTALL_DIR`, made from the world's directory.
fn without_uv(pythons: impl FnOnce(&Path) -> Option<PathBuf>) -> (World, tempfile::TempDir) {
    let empty = tempfile::tempdir().unwrap();
    let mut world = World::new(&small_wheel(), empty.path().display().to_string(), None);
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
/// that the plugin's manifest asks for. Each fails with the code of that cause and its install
/// hint, instead of installing a plugin that cannot run.
#[test]
fn sync_without_uv_fails_closed_for_a_python_plugin() {
    let (world, _empty) = without_uv(|_| None);

    for out in [world.add(), world.slopvac(&["plugins", "sync", "--json"])] {
        let (code, message) = failure(&out);
        assert_eq!(code, "plugins-pyenv-uv-not-found", "{message}");
        assert!(message.contains("plugin `acme`"), "{message}");
        assert!(
            message.contains("to build the plugin's Python environment"),
            "{message}"
        );
        assert!(
            message.contains(
                "the rule is the `runtime` entry in docs/contract/plugins.md; one setup that passes is the uv executable in `$HOME/.local/bin`, on `PATH`, when only you and root can write along that whole path"
            ),
            "{message}"
        );
    }
    assert!(!has_trees(&world), "a tree was installed");
}

/// uv's interpreter directory is refused before anything runs when it resolves inside the
/// project, or when others can change it or a directory above it (threat model
/// Y6). No uv is on `PATH`, so a directory that passed would fail with
/// `plugins-pyenv-uv-not-found` instead.
#[rstest::rstest]
#[case::inside_the_project(|root: &Path| mkdir(&root.join("project/.pythons"), 0o700))]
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

/// A user-owned interpreter directory outside the project passes although both sit in a git
/// work tree that encloses the project, as uv's default does under a home directory kept in git:
/// the project is the root that slopvac resolved, not the enclosing checkout. No uv is on
/// `PATH`, so the run gets past the directory check and fails for the missing uv.
#[test]
fn an_interpreter_directory_outside_the_project_passes_under_a_tracked_home() {
    let (world, _empty) = without_uv(|root| {
        mkdir(&root.join(".git"), 0o700);
        Some(mkdir(&root.join("home/data/uv/python"), 0o700))
    });

    for out in [world.add(), world.slopvac(&["plugins", "sync", "--json"])] {
        let (code, message) = failure(&out);
        assert_eq!(code, "plugins-pyenv-uv-not-found", "{message}");
    }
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
