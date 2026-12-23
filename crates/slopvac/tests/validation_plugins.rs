//! The validation plugins of `examples/validation-plugins` (bead slopvac-8l4.23.169).
//!
//! `index.toml` lists every pack. Each pack has a `fixtures/<fixture>/cases.json` that holds
//! the exact expected result of each walk-through case: the packs to install, the config, the
//! input files, and per step the `slopvac` arguments, the exit code and the structured fields
//! of the output. These tests run each case through the installed binary, the real host:
//!
//! - `host::<pack>` installs the staged packs into a fresh project with
//!   `slopvac --offline plugins add <id> --source ./<id>` and `plugins trust`, as a user does,
//!   then runs every step and checks it. Each case starts from a new project and new per-user
//!   directories, which is the reset the READMEs describe.
//!   A step may also set `env` and check `stderr_contains`: the SDK refusals log a withheld
//!   standard-error line under `SLOPVAC_LOG=debug`, whose length names the refusal.
//! - `managed::<pack>` installs a Python pack as it ships, for the managed Python runtime, with
//!   its `pylock.toml` and SDK wheel, through the offline installer of the host (the lock and the
//!   wheel hashes are checked there), then adds, syncs and trusts it through the CLI and runs the
//!   first case of its fixture. While the CLI builds no managed environment, only
//!   `managed::py_tagger_wiring_gap` runs the CLI part, and it expects that one cause;
//!   `managed::py_tagger_rejects_a_corrupt_lock_or_wheel` proves the installer check can fail. The `host::` and `referee::` tests of a Python pack run its native stage instead:
//!   the same `plugin.py` started by a `bin/probe` launcher in an SDK environment of the
//!   staging (`scripts/validation-plugins/stage.sh`).
//! - `referee::<pack>` runs the pure-Python conformance suite (P1 to P24) against each code
//!   plugin's staged executable with its own manifest, and expects the statuses of the SDK
//!   examples of the same hook kind: the cases that apply pass, the others skip. A pack's
//!   `referee_skip` in the index adds the cases that cannot apply to it, each with its reason.
//!
//! The packs are staged by `scripts/validation-plugins/stage.sh` into
//! `target/validation-plugins` (or `$VP_STAGED`). The nextest setup scripts
//! `stage-validation-plugins` and `stage-validation-plugins-ts` (`.config/nextest.toml`) stage
//! them before the first test of this binary. In CI a missing pack fails the test; elsewhere,
//! such as under plain `cargo test`, the test skips with a note.
#![cfg(unix)]
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

fn in_ci() -> bool {
    std::env::var_os("CI").is_some()
}

fn examples() -> PathBuf {
    Path::new(ROOT).join("examples/validation-plugins")
}

/// The directory the packs are staged in.
fn staged_dir() -> PathBuf {
    std::env::var_os("VP_STAGED").map_or_else(
        || Path::new(ROOT).join("target/validation-plugins"),
        PathBuf::from,
    )
}

/// The staged pack `id`, or `None` with a note when it is not staged outside CI.
fn staged(id: &str) -> Option<PathBuf> {
    staged_in(&staged_dir(), id, true)
}

/// Whether the pack `id` under `root` is completely staged: [`staged_dir`] for the native
/// stage, its `managed` directory for a Python pack as it ships. A native code pack is complete
/// only with its executable (`native`): the manifest alone is a partial stage. A managed copy
/// has no executable; it is complete only with `plugin.py`, its `pylock.toml` and every wheel
/// the lock names, which stage.sh publishes together.
fn staged_complete(root: &Path, id: &str, native: bool) -> bool {
    let dir = root.join(id);
    if !dir.join("slopvac-plugin.toml").is_file() {
        return false;
    }
    if native {
        return entry(id).kind != "code" || dir.join("bin/probe").is_file();
    }
    dir.join("plugin.py").is_file()
        && locked_wheels(&dir)
            .is_some_and(|w| !w.is_empty() && w.iter().all(|wheel| dir.join(wheel).is_file()))
}

/// The wheel paths that the `pylock.toml` of the managed copy `dir` names, or `None` when it
/// is missing or not a lock.
fn locked_wheels(dir: &Path) -> Option<Vec<String>> {
    let lock: toml::Table =
        toml::from_str(&fs::read_to_string(dir.join("pylock.toml")).ok()?).ok()?;
    let mut wheels = Vec::new();
    for package in lock.get("packages")?.as_array()? {
        for wheel in package.get("wheels")?.as_array()? {
            wheels.push(wheel.get("path")?.as_str()?.to_owned());
        }
    }
    Some(wheels)
}

/// The pack `id` staged under `root` (see [`staged_complete`]), or `None` with a note when it
/// is not staged outside CI.
#[expect(
    clippy::print_stderr,
    reason = "a skipped or expected-to-fail case leaves a note in the test output"
)]
fn staged_in(root: &Path, id: &str, native: bool) -> Option<PathBuf> {
    let dir = root.join(id);
    if staged_complete(root, id, native) {
        return Some(dir);
    }
    assert!(
        !in_ci(),
        "CI must stage the validation plugins: no {} (scripts/validation-plugins/stage.sh)",
        dir.display()
    );
    eprintln!(
        "skipped: {id} is not staged; run scripts/validation-plugins/stage.sh {id}, or the \
         nextest setup script does"
    );
    None
}

/// One `[[plugin]]` entry of `index.toml`.
#[derive(Debug, Clone)]
struct Entry {
    id: String,
    kind: String,
    language: String,
    decorator: String,
    path: String,
    fixture: String,
    /// The code of a product bug that stops the pack's cases (`known_bug_code`), if any.
    known_bug: Option<String>,
    /// For a Python pack, the code of a product bug that stops its managed install
    /// (`managed_bug_code`), if any.
    managed_bug: Option<String>,
    /// The conformance cases that skip for this pack on top of those of its hook kind
    /// (`referee_skip`), each with its reason in the index.
    referee_skip: Vec<String>,
}

#[expect(
    clippy::panic,
    clippy::unwrap_used,
    reason = "test helper: a panic is a failed test"
)]
fn index() -> Vec<Entry> {
    let text = fs::read_to_string(examples().join("index.toml")).unwrap();
    let doc: toml::Table = toml::from_str(&text).unwrap();
    doc["plugin"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            let s = |key: &str| {
                p.get(key)
                    .and_then(toml::Value::as_str)
                    .unwrap_or_else(|| panic!("index.toml: an entry has no {key}: {p}"))
                    .to_owned()
            };
            Entry {
                id: s("id"),
                kind: s("type"),
                language: s("language"),
                decorator: s("decorator"),
                path: s("path"),
                fixture: s("fixture"),
                known_bug: p
                    .get("known_bug_code")
                    .and_then(toml::Value::as_str)
                    .map(str::to_owned),
                managed_bug: p
                    .get("managed_bug_code")
                    .and_then(toml::Value::as_str)
                    .map(str::to_owned),
                referee_skip: p
                    .get("referee_skip")
                    .and_then(toml::Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(|c| c.as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default(),
            }
        })
        .collect()
}

#[expect(clippy::panic, reason = "test helper: a panic is a failed test")]
fn entry(id: &str) -> Entry {
    index()
        .into_iter()
        .find(|e| e.id == id)
        .unwrap_or_else(|| panic!("index.toml lists no {id}"))
}

/// The cases of `fixture`, with `{plugin}` replaced by `plugin`.
#[expect(
    clippy::panic,
    clippy::unwrap_used,
    reason = "test helper: a panic is a failed test"
)]
fn cases(fixture: &str, plugin: &str) -> Vec<Value> {
    let path = examples().join("fixtures").join(fixture).join("cases.json");
    let text = fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .replace("{plugin}", plugin);
    let doc: Value = serde_json::from_str(&text).unwrap();
    let cases = doc["cases"].as_array().unwrap().clone();
    assert!(
        !cases.is_empty(),
        "{}: no cases, so nothing would run",
        path.display()
    );
    for case in &cases {
        let steps = case["steps"].as_array();
        assert!(
            steps.is_some_and(|s| !s.is_empty()),
            "{}: case {} has no steps, so it would pass without a check",
            path.display(),
            case["id"]
        );
    }
    cases
}

/// A project with per-user directories of its own, for one case.
struct World {
    dir: tempfile::TempDir,
    head: String,
    lists: Vec<String>,
    config: String,
}

impl World {
    fn project(&self) -> PathBuf {
        self.dir.path().join("project")
    }

    fn spawn_log(&self) -> PathBuf {
        self.dir.path().join("spawns")
    }

    fn slopvac(&self) -> Command {
        let home = self.dir.path().join("home");
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_slopvac"));
        cmd.current_dir(self.project())
            .env("SLOPVAC_NO_UPDATE_CHECK", "1")
            .env("HOME", &home)
            .env("XDG_CACHE_HOME", home.join("cache"))
            .env("XDG_CONFIG_HOME", home.join("config"))
            .env("XDG_DATA_HOME", home.join("data"))
            .env("XDG_STATE_HOME", home.join("state"))
            .env("NO_COLOR", "1");
        for var in [
            "SLOPVAC_OFFLINE",
            "SLOPVAC_LOG",
            "SLOPVAC_CACHE_DIR",
            "SLOPVAC_TRUST",
            "CI",
            "GITHUB_ACTIONS",
            "FORCE_COLOR",
            "CLICOLOR_FORCE",
        ] {
            cmd.env_remove(var);
        }
        cmd
    }

    /// Write the project config: the top-level keys, the listed packs, then the tables.
    #[expect(clippy::unwrap_used, reason = "test helper: a panic is a failed test")]
    fn write_config(&self) {
        let mut text = format!("schema_version = 3\n{}\n", self.head);
        for id in &self.lists {
            writeln!(
                text,
                "[[plugins]]\nid = \"{id}\"\nsource = \"./{id}\"\nversion = \"^1.0.0\"\n"
            )
            .unwrap();
        }
        text.push_str(&self.config);
        fs::write(self.project().join("slopvac.toml"), text).unwrap();
    }

    /// Run one setup command and require exit 0.
    #[expect(clippy::unwrap_used, reason = "test helper: a panic is a failed test")]
    fn must(&self, args: &[&str]) {
        let out = self.slopvac().args(args).output().unwrap();
        assert!(
            out.status.success(),
            "`slopvac {}` failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// A project with `packs` staged under `from` added and, with `trust`, trusted, and the
    /// case's config and input files.
    #[expect(clippy::unwrap_used, reason = "test helper: a panic is a failed test")]
    fn new(case: &Value, fixture: &Path, from: &Path, trust: bool) -> Option<Self> {
        let world = Self {
            dir: tempfile::tempdir().unwrap(),
            head: str_of(&case["head"]),
            lists: Vec::new(),
            config: str_of(&case["config"]),
        };
        fs::create_dir_all(world.project()).unwrap();
        fs::write(world.project().join("slopvac.toml"), "schema_version = 3\n").unwrap();
        let packs = strings(&case["packs"]);
        for id in &packs {
            let dest = world.project().join(id);
            copy_tree(&staged_in(from, id, !from.ends_with("managed"))?, &dest);
            if case["spawn_log"] == true {
                let manifest = dest.join("slopvac-plugin.toml");
                let text = fs::read_to_string(&manifest).unwrap();
                let arg = format!("args = [{:?}]", world.spawn_log().display().to_string());
                assert!(
                    text.contains("args = []"),
                    "{id}: no `args = []` to replace"
                );
                fs::write(&manifest, text.replacen("args = []", &arg, 1)).unwrap();
            }
            world.must(&[
                "--offline",
                "plugins",
                "add",
                id,
                "--source",
                &format!("./{id}"),
            ]);
        }
        for id in packs.iter().filter(|_| trust) {
            world.must(&["--offline", "plugins", "trust", id]);
        }
        let lists = strings(&case["lists"]);
        let world = Self {
            lists: if lists.is_empty() { packs } else { lists },
            ..world
        };
        world.write_config();
        if let Some(files) = case["files"].as_object() {
            for (rel, from) in files {
                let dest = world.project().join(rel);
                fs::create_dir_all(dest.parent().unwrap()).unwrap();
                fs::copy(fixture.join(from.as_str().unwrap()), dest).unwrap();
            }
        }
        Some(world)
    }

    fn spawns(&self) -> usize {
        fs::read_to_string(self.spawn_log()).map_or(0, |s| s.lines().count())
    }

    /// Apply the config changes of `step` and run its command.
    #[expect(clippy::unwrap_used, reason = "test helper: a panic is a failed test")]
    fn run_step(&mut self, step: &Value) -> (Vec<String>, std::process::Output) {
        if let Some(head) = step["head"].as_str() {
            head.clone_into(&mut self.head);
        }
        if let Some(config) = step["config"].as_str() {
            self.config.push_str(config);
        }
        if step["lists"].is_array() {
            self.lists = strings(&step["lists"]);
        }
        self.write_config();
        let args = strings(&step["run"]);
        let mut cmd = self.slopvac();
        if let Some(env) = step["env"].as_object() {
            for (key, value) in env {
                cmd.env(key, value.as_str().unwrap());
            }
        }
        let out = cmd.args(&args).output().unwrap();
        (args, out)
    }

    /// Run one step and check every expectation it lists.
    #[expect(
        clippy::panic,
        clippy::unwrap_used,
        reason = "test helper: a panic is a failed test"
    )]
    fn step(&mut self, step: &Value, at: &str) {
        let (args, out) = self.run_step(step);
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
        let at = format!("{at} `slopvac {}`", args.join(" "));
        let context = format!("{at}\nstdout: {stdout}\nstderr: {stderr}");
        assert_eq!(
            out.status.code(),
            step["exit"].as_i64().map(|c| i32::try_from(c).unwrap()),
            "exit code of {context}"
        );
        if let Some(want) = step["stdout"].as_str() {
            assert_eq!(stdout, want, "stdout of {context}");
        }
        for want in strings(&step["stdout_contains"]) {
            assert!(
                stdout.contains(&want),
                "want {want:?} in the stdout of {context}"
            );
        }
        for want in strings(&step["stdout_lacks"]) {
            assert!(
                !stdout.contains(&want),
                "want no {want:?} in the stdout of {context}"
            );
        }
        for want in strings(&step["stderr_contains"]) {
            assert!(
                stderr.contains(&want),
                "want {want:?} in the stderr of {context}"
            );
        }
        if let Some(code) = step["stderr_code"].as_str() {
            assert_eq!(
                diagnostic_code(&stderr),
                Some(code),
                "error code of {context}"
            );
        }
        if let Some(checks) = step["json"].as_array() {
            let doc: Value = serde_json::from_str(&stdout)
                .unwrap_or_else(|e| panic!("no JSON on stdout ({e}) of {context}"));
            for check in checks {
                check_json(&doc, check, &context);
            }
        }
        if let Some(files) = step["files"].as_object() {
            for (rel, want) in files {
                let got = fs::read_to_string(self.project().join(rel))
                    .unwrap_or_else(|e| panic!("{rel}: {e} after {context}"));
                assert_eq!(Some(got.as_str()), want.as_str(), "{rel} after {context}");
            }
        }
        for rel in strings(&step["absent"]) {
            assert!(
                !self.project().join(&rel).exists(),
                "{rel} exists after {context}"
            );
        }
        if let Some(n) = step["spawns"].as_u64() {
            assert_eq!(self.spawns() as u64, n, "plugin starts after {context}");
        }
    }
}

fn str_of(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_owned()
}

#[expect(
    clippy::panic,
    clippy::unwrap_used,
    reason = "test helper: a panic is a failed test"
)]
fn strings(v: &Value) -> Vec<String> {
    match v {
        Value::Null => Vec::new(),
        Value::Array(a) => a.iter().map(|s| s.as_str().unwrap().to_owned()).collect(),
        other => panic!("an assertion list must be an array of strings, not {other}"),
    }
}

/// The code of the first `error[<code>]:` diagnostic. Only a command that prints no JSON on a
/// failure (`review`, `setup`) is checked this way: the code is the stable part of the line.
fn diagnostic_code(stderr: &str) -> Option<&str> {
    stderr.lines().find_map(|l| {
        l.strip_prefix("error[")?
            .split_once("]:")
            .map(|(code, _)| code)
    })
}

/// Whether `actual` holds every field of `want`, recursively for objects. Any other value
/// compares equal.
fn matches(actual: &Value, want: &Value) -> bool {
    match want {
        Value::Object(fields) => fields
            .iter()
            .all(|(key, w)| actual.get(key).is_some_and(|a| matches(a, w))),
        other => actual == other,
    }
}

/// One check of `cases.json`: `equals`, `contains` (an array element that matches, or a
/// substring), or `count` of the array elements that match `where`.
#[expect(
    clippy::panic,
    clippy::unwrap_used,
    reason = "test helper: a panic is a failed test"
)]
fn check_json(doc: &Value, check: &Value, context: &str) {
    let pointer = check["pointer"].as_str().unwrap();
    let actual = doc
        .pointer(pointer)
        .unwrap_or_else(|| panic!("no {pointer} in the output of {context}"));
    if let Some(want) = check.get("equals") {
        assert_eq!(actual, want, "{pointer} of {context}");
    }
    if let Some(want) = check.get("contains") {
        let found = match (actual, want) {
            (Value::Array(items), w) => items.iter().any(|a| matches(a, w)),
            (Value::String(s), Value::String(w)) => s.contains(w.as_str()),
            _ => false,
        };
        assert!(found, "{pointer} holds no {want} in {context}");
    }
    if let Some(n) = check["count"].as_u64() {
        let items = actual
            .as_array()
            .unwrap_or_else(|| panic!("{pointer} is no array in {context}"));
        let want = &check["where"];
        let got = items.iter().filter(|a| matches(a, want)).count();
        assert_eq!(
            got as u64, n,
            "{pointer} entries matching {want} in {context}"
        );
    }
}

#[expect(clippy::unwrap_used, reason = "test helper: a panic is a failed test")]
fn copy_tree(from: &Path, to: &Path) {
    use std::os::unix::fs::PermissionsExt;
    fs::create_dir_all(to).unwrap();
    for item in fs::read_dir(from).unwrap() {
        let item = item.unwrap();
        let dest = to.join(item.file_name());
        if item.file_type().unwrap().is_dir() {
            copy_tree(&item.path(), &dest);
        } else {
            fs::copy(item.path(), &dest).unwrap();
            let mode = item.metadata().unwrap().permissions().mode();
            fs::set_permissions(&dest, fs::Permissions::from_mode(mode)).unwrap();
        }
    }
}

/// Run every case of `fixture` for `plugin`. With a known product bug, each case's first
/// `lint` step must still fail with that bug's code, and the case stops there; the steps
/// before it run as written. A fix makes the test fail, so the marker comes out of the index.
/// A case that never reaches a `lint` step fails too: the marker must be consumed.
#[expect(clippy::unwrap_used, reason = "test helper: a panic is a failed test")]
#[expect(
    clippy::print_stderr,
    reason = "a skipped or expected-to-fail case leaves a note in the test output"
)]
fn run_fixture(fixture: &str, plugin: &str, known_bug: Option<&str>) {
    let dir = examples().join("fixtures").join(fixture);
    for case in cases(fixture, plugin) {
        let id = case["id"].as_str().unwrap().to_owned();
        let Some(mut world) = World::new(&case, &dir, &staged_dir(), true) else {
            return;
        };
        let mut reached = false;
        for (n, step) in case["steps"].as_array().unwrap().iter().enumerate() {
            let at = format!("{plugin} {fixture}/{id} step {}:", n + 1);
            match known_bug {
                Some(code) if step["run"][0] == "lint" => {
                    let (args, out) = world.run_step(step);
                    let stderr = String::from_utf8_lossy(&out.stderr);
                    assert_eq!(
                        (out.status.code(), diagnostic_code(&stderr)),
                        (Some(2), Some(code)),
                        "{at} `slopvac {}` no longer shows the known bug {code}; remove \
                         known_bug from index.toml: {stderr}",
                        args.join(" ")
                    );
                    eprintln!("{at} expected to fail: known bug {code}");
                    reached = true;
                    break;
                }
                _ => world.step(step, &at),
            }
        }
        assert!(
            known_bug.is_none() || reached,
            "{plugin} {fixture}/{id}: no `lint` step reaches the known bug {known_bug:?}"
        );
    }
}

/// The host cases of the pack `id`.
fn host(id: &str) {
    let e = entry(id);
    run_fixture(&e.fixture, &e.id, e.known_bug.as_deref());
}

/// The files of `dir` as `(relative path, bytes)`, in path order.
#[expect(clippy::unwrap_used, reason = "test helper: a panic is a failed test")]
fn tree_files(dir: &Path, prefix: &Path, out: &mut Vec<(PathBuf, Vec<u8>)>) {
    let mut items: Vec<_> = fs::read_dir(dir).unwrap().map(|i| i.unwrap()).collect();
    items.sort_by_key(fs::DirEntry::file_name);
    for item in items {
        let path = prefix.join(item.file_name());
        if item.file_type().unwrap().is_dir() {
            tree_files(&item.path(), &path, out);
        } else {
            out.push((path, fs::read(item.path()).unwrap()));
        }
    }
}

/// The managed copy `pack` as the offline installer of the host reads it: the tree is archived
/// and extracted into a private store, and the same `uv`-driven build that `plugins sync` runs
/// for a managed Python pack (`EnvStore::build_as`, offline) installs its locked wheels. The
/// lock and each wheel hash are checked there, independent of the CLI wiring. The error is the
/// installer's refusal.
#[expect(
    clippy::panic,
    clippy::unwrap_used,
    reason = "test helper: a panic is a failed test"
)]
fn install_offline(pack: &Path, scratch: &Path) -> Result<(), String> {
    use slopvac_plugins::extract::{ExecSource, Limits, extract_targz};
    use slopvac_plugins::pyenv::{EnvStore, InstallNetwork, Installer};

    let mut files = Vec::new();
    tree_files(pack, Path::new(""), &mut files);
    let mut tar = tar::Builder::new(Vec::new());
    for (path, bytes) in &files {
        let mut header = tar::Header::new_gnu();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        tar.append_data(&mut header, path, bytes.as_slice())
            .unwrap();
    }
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    std::io::Write::write_all(&mut gz, &tar.into_inner().unwrap()).unwrap();
    let archive = gz.finish().unwrap();
    let extracted = extract_targz(
        archive.as_slice(),
        &scratch.join("cache"),
        Limits::default(),
    )
    .map_err(|e| e.to_string())?;
    let uv = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|d| d.join("uv"))
        .find(|p| p.is_file())
        .unwrap_or_else(|| panic!("no uv on PATH"));
    let dir = Command::new(&uv).args(["python", "dir"]).output().unwrap();
    let installer = Installer {
        uv,
        python_install_dir: PathBuf::from(String::from_utf8(dir.stdout).unwrap().trim()),
        python: ">=3.11".into(),
        network: InstallNetwork::Offline,
    };
    fs::create_dir_all(scratch.join("project")).unwrap();
    EnvStore::open(scratch.join("envs"), scratch.join("project"))
        .build_as(
            &installer,
            &extracted.root,
            &extracted.hash,
            ExecSource::Listed,
        )
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// The sentence of the refusal that `plugins trust` gives when the CLI has no managed Python
/// environments (`CliText::WhyNoEnvs`): the one cause the known bug covers.
const NO_ENVS: &str = "the managed Python environments are not available";

/// The managed install of the Python pack `id`: the pack as it ships, with `pylock.toml` and the
/// SDK wheel.
///
/// 1. The staged copy is installed through the offline installer (`install_offline`), which
///    checks the lock and every wheel hash. This holds whatever the CLI wiring.
/// 2. The pack is added, synced offline and trusted through the CLI, then the steps of its
///    fixture's first case run. While the CLI builds no managed environment (`managed_bug_code`,
///    bead slopvac-8l4.9.216.23), only `managed_wiring_gap` runs this step, for one pack, and it
///    expects exactly that cause; a fix makes it fail, so the marker comes out of the index.
#[expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test helper: a panic is a failed test"
)]
fn managed(id: &str) {
    let e = entry(id);
    assert_eq!(
        e.language, "python",
        "{id}: only a Python pack has a managed install"
    );
    let Some(pack) = staged_in(&staged_dir().join("managed"), id, false) else {
        return;
    };
    let scratch = tempfile::tempdir().unwrap();
    if let Err(why) = install_offline(&pack, scratch.path()) {
        panic!("{id}: the offline installer refuses the managed copy: {why}");
    }
    if e.managed_bug.is_none() {
        managed_via_cli(&e);
    }
}

/// Add, sync and trust the managed pack of `e` through the CLI, then run the steps of its
/// fixture's first case.
#[expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test helper: a panic is a failed test"
)]
fn managed_via_cli(e: &Entry) {
    let id = e.id.as_str();
    let dir = examples().join("fixtures").join(&e.fixture);
    let case = cases(&e.fixture, &e.id)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("{}: no case", e.fixture));
    let Some(mut world) = World::new(&case, &dir, &staged_dir().join("managed"), false) else {
        return;
    };
    world.must(&["--offline", "plugins", "sync"]);
    let trust = world
        .slopvac()
        .args(["--offline", "plugins", "trust", id])
        .output()
        .unwrap();
    assert!(
        trust.status.success(),
        "{id}: `plugins trust` failed: {}",
        String::from_utf8_lossy(&trust.stderr)
    );
    for (n, step) in case["steps"].as_array().unwrap().iter().enumerate() {
        world.step(step, &format!("{id} managed {} step {}:", e.fixture, n + 1));
    }
}

/// Negative controls of the artifact check: the pristine managed copy installs, and a copy with
/// a corrupted `pylock.toml`, or a wheel whose bytes no longer match the hash in the lock, is
/// refused by the same offline installer. Without them a green `managed::<pack>` could mean
/// that nothing was checked.
#[expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test helper: a panic is a failed test"
)]
fn managed_rejects_corrupt_inputs() {
    let Some(pack) = staged_in(&staged_dir().join("managed"), "py-tagger", false) else {
        return;
    };
    let scratch = tempfile::tempdir().unwrap();
    let copy = |name: &str| {
        let to = scratch.path().join(name).join("py-tagger");
        copy_tree(&pack, &to);
        to
    };
    let run =
        |name: &str, to: &Path| install_offline(to, &scratch.path().join(format!("run-{name}")));
    let good = copy("good");
    if let Err(why) = run("good", &good) {
        panic!("the pristine managed copy does not install: {why}");
    }
    let bad_lock = copy("lock");
    let lock = fs::read_to_string(bad_lock.join("pylock.toml")).unwrap();
    fs::write(
        bad_lock.join("pylock.toml"),
        lock.replace("lock-version = \"1.0\"", "lock-version = ["),
    )
    .unwrap();
    let Err(refused) = run("lock", &bad_lock) else {
        panic!("a corrupted pylock.toml installed");
    };
    assert!(refused.contains("the Python lock is refused"), "{refused}");
    let bad_wheel = copy("wheel");
    let wheel = locked_wheels(&bad_wheel).unwrap().remove(0);
    let mut bytes = fs::read(bad_wheel.join(&wheel)).unwrap();
    bytes.extend_from_slice(b"tampered");
    fs::write(bad_wheel.join(&wheel), bytes).unwrap();
    let Err(refused) = run("wheel", &bad_wheel) else {
        panic!("a wheel with another hash installed");
    };
    assert!(refused.contains("the lock pins"), "{refused}");
}

/// The one guard for the known CLI wiring bug (slopvac-8l4.9.216.23): with the managed pack of
/// `py-tagger` added and synced, `plugins trust` must exit 2 with `managed_bug_code` and the
/// sentence `NO_ENVS`, and nothing else. A loader, cache or lock failure carries the same code
/// with another sentence, so it fails here. A fix of the bug makes the test fail, so the marker
/// comes out of the index.
#[expect(
    clippy::print_stderr,
    clippy::unwrap_used,
    reason = "a known-bug case leaves a note in the test output"
)]
fn managed_wiring_gap() {
    let e = entry("py-tagger");
    let Some(code) = e.managed_bug.as_deref() else {
        return;
    };
    let dir = examples().join("fixtures").join(&e.fixture);
    let case = cases(&e.fixture, &e.id).into_iter().next().unwrap();
    let Some(world) = World::new(&case, &dir, &staged_dir().join("managed"), false) else {
        return;
    };
    world.must(&["--offline", "plugins", "sync"]);
    let trust = world
        .slopvac()
        .args(["--offline", "plugins", "trust", &e.id])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&trust.stderr);
    assert_eq!(
        (trust.status.code(), diagnostic_code(&stderr)),
        (Some(2), Some(code)),
        "`plugins trust` of the managed pack no longer shows the known bug {code}; remove \
         managed_bug from index.toml: {stderr}"
    );
    assert!(
        stderr.contains(NO_ENVS),
        "the refusal is not the missing managed environments ({NO_ENVS}): {stderr}"
    );
    eprintln!("py-tagger managed: expected to fail: known bug {code}: {NO_ENVS}");
}

/// The pure-Python conformance suite, as `slopvac-plugin-node::conformance` runs it.
mod suite {
    use super::*;

    /// What the suite imports from its optional dependencies.
    const PROBE: &str = "from jsonschema import Draft202012Validator, validators\n\
                         from referencing import Registry, Resource";

    fn locked() -> Vec<String> {
        ["uv", "run", "-q", "--locked", "--project", ROOT, "python"]
            .map(str::to_owned)
            .to_vec()
    }

    fn probe(python: &[String]) -> Result<(), String> {
        let out = Command::new(&python[0])
            .args(&python[1..])
            .args(["-c", PROBE])
            .current_dir(ROOT)
            .output()
            .map_err(|e| e.to_string())?;
        if out.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).into_owned())
        }
    }

    /// The locked uv environment in CI; outside CI also `python3` and a throwaway uv
    /// environment, or `None` with a note.
    #[expect(clippy::panic, reason = "test helper: a panic is a failed test")]
    #[expect(
        clippy::print_stderr,
        reason = "a skipped or expected-to-fail case leaves a note in the test output"
    )]
    pub(super) fn python() -> Option<Vec<String>> {
        if in_ci() {
            let python = locked();
            if let Err(e) = probe(&python) {
                panic!("CI must run the suite in the locked uv environment: {python:?}: {e}");
            }
            return Some(python);
        }
        let uv = [
            "uv",
            "run",
            "-q",
            "--no-project",
            "--python",
            ">=3.11",
            "--with",
            "jsonschema>=4.18",
            "python",
        ]
        .map(str::to_owned)
        .to_vec();
        let found = [locked(), vec!["python3".to_owned()], uv]
            .into_iter()
            .find(|args| probe(args).is_ok());
        if found.is_none() {
            eprintln!("skipped: no uv and no python3 with jsonschema 4.18 or later");
        }
        found
    }

    /// The cases that skip for a hook kind, as for the SDK examples of that kind.
    #[expect(clippy::panic, reason = "test helper: a panic is a failed test")]
    fn skipped(decorator: &str) -> &'static [&'static str] {
        match decorator {
            "tagger" | "extractor" | "scorer" => {
                &["P16", "P17", "P18", "P20", "P21", "P22", "P23", "P24"]
            }
            "fixer" => &["P16", "P17", "P20", "P21", "P22", "P23", "P24"],
            "reporter" => &["P7", "P16", "P17", "P18", "P20", "P21", "P22", "P23", "P24"],
            "provider" => &["P7", "P8", "P17", "P18", "P20", "P21", "P22", "P23", "P24"],
            "recipe" => &["P7", "P16", "P18", "P20", "P21", "P22", "P23", "P24"],
            "binary-extractor" => &["P16", "P17", "P18"],
            other => panic!("no expected statuses for the hook kind {other}"),
        }
    }

    /// Run the suite against the staged pack `id` and check every case.
    #[expect(
        clippy::panic,
        clippy::unwrap_used,
        reason = "test helper: a panic is a failed test"
    )]
    pub(super) fn check(id: &str) {
        let e = entry(id);
        assert_eq!(e.kind, "code", "{id}: only SDK plugins face the suite");
        let Some(python) = python() else {
            return;
        };
        let Some(pack) = staged(id) else {
            return;
        };
        let inputs = examples()
            .join("fixtures")
            .join(&e.fixture)
            .join("conformance-inputs.json");
        let out = Command::new(&python[0])
            .args(&python[1..])
            .args(["-m", "slopvac_plugin.conformance", "--format", "json"])
            .arg("--manifest")
            .arg(pack.join("slopvac-plugin.toml"))
            .arg("--inputs")
            .arg(inputs)
            .arg("--")
            .arg(pack.join("bin/probe"))
            .env(
                "PYTHONPATH",
                Path::new(ROOT).join("packages/slopvac-plugin/src"),
            )
            .output()
            .unwrap();
        let report: Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|err| {
            panic!(
                "{id}: no report ({err}): {}",
                String::from_utf8_lossy(&out.stderr)
            )
        });
        let got: BTreeMap<String, String> = report["results"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                (
                    r["id"].as_str().unwrap().to_owned(),
                    r["status"].as_str().unwrap().to_owned(),
                )
            })
            .collect();
        let want: BTreeMap<String, String> = (1..=24)
            .map(|n| format!("P{n}"))
            .map(|case| {
                let status = if skipped(&e.decorator).contains(&case.as_str())
                    || e.referee_skip.contains(&case)
                {
                    "skip"
                } else {
                    "pass"
                };
                (case, status.to_owned())
            })
            .collect();
        assert_eq!(got, want, "{id}: {report}");
        assert!(out.status.success(), "{id}: the suite exited non-zero");
    }
}

/// `index.toml` names every pack directory once, with an existing fixture, and each language
/// directory holds only listed packs. The docs table and these tests read it, so a pack it
/// leaves out would have neither.
#[test]
fn the_index_lists_every_pack_with_its_fixture() {
    let entries = index();
    let mut listed: Vec<String> = entries.iter().map(|e| e.path.clone()).collect();
    listed.sort();
    let mut found = Vec::new();
    for lang in ["data", "rust", "ts", "python"] {
        for item in fs::read_dir(examples().join(lang)).unwrap() {
            let path = item.unwrap().path();
            if path.join("slopvac-plugin.toml").is_file() {
                let name = path.file_name().unwrap().to_str().unwrap();
                found.push(format!("{lang}/{name}"));
            }
        }
    }
    found.sort();
    assert_eq!(listed, found);
    for e in &entries {
        assert!(e.path.ends_with(&format!("/{}", e.id)), "{e:?}");
        let fixture = examples()
            .join("fixtures")
            .join(&e.fixture)
            .join("cases.json");
        assert!(fixture.is_file(), "{e:?}: no {}", fixture.display());
        // Loads the cases: it fails on no cases and on a case with no steps.
        cases(&e.fixture, &e.id);
        assert!(
            e.managed_bug.is_none() || e.language == "python",
            "{e:?}: only a Python pack has a managed install"
        );
        assert!(
            ["data", "rust", "typescript", "python"].contains(&e.language.as_str()),
            "{e:?}"
        );
    }
}

/// A managed copy that stage.sh was interrupted on holds a manifest and no more: it is not
/// staged. It is complete only with `plugin.py`, its lock and every wheel the lock names.
#[test]
fn a_managed_copy_is_staged_only_with_its_plugin_lock_and_wheel() {
    let scratch = tempfile::tempdir().unwrap();
    let pack = scratch.path().join("py-tagger");
    let write = |name: &str, text: &str| {
        let path = pack.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    };
    let lock = "lock-version = \"1.0\"\n[[packages]]\nname = \"x\"\nversion = \"1\"\n\
                wheels = [{ path = \"wheels/x-1-py3-none-any.whl\", hashes = { sha256 = \"00\" } }]\n";
    write("slopvac-plugin.toml", "name = \"py-tagger\"\n");
    assert!(
        !staged_complete(scratch.path(), "py-tagger", false),
        "manifest only"
    );
    write("plugin.py", "");
    write("pylock.toml", lock);
    assert!(
        !staged_complete(scratch.path(), "py-tagger", false),
        "no wheel"
    );
    write("wheels/x-1-py3-none-any.whl", "wheel");
    assert!(staged_complete(scratch.path(), "py-tagger", false));
    fs::remove_file(pack.join("plugin.py")).unwrap();
    assert!(
        !staged_complete(scratch.path(), "py-tagger", false),
        "no plugin.py"
    );
    write("plugin.py", "");
    write("pylock.toml", "this is not a lock");
    assert!(
        !staged_complete(scratch.path(), "py-tagger", false),
        "unreadable lock"
    );
}

/// One host test and, for an SDK plugin, one conformance test per pack. The data packs that
/// share a fixture run under the first of them.
macro_rules! packs {
    (host: $($name:ident => $id:literal),* $(,)?) => {
        mod host {
            $(#[test] fn $name() { super::host($id); })*
        }
    };
}

macro_rules! managed {
    ($($name:ident => $id:literal),* $(,)?) => {
        mod managed {
            $(#[test] fn $name() { super::managed($id); })*
            // Named `py_` so the nextest setup script stages the Python packs for it.
            #[test] fn py_tagger_wiring_gap() { super::managed_wiring_gap(); }
            #[test] fn py_tagger_rejects_a_corrupt_lock_or_wheel() { super::managed_rejects_corrupt_inputs(); }
        }
    };
}

macro_rules! referees {
    ($($name:ident => $id:literal),* $(,)?) => {
        mod referee {
            $(#[test] fn $name() { super::suite::check($id); })*
        }
    };
}

packs!(host:
    data_full => "data-full",
    data_controls => "data-bad-style",
    data_dep => "data-dep",
    data_blocklist => "data-blocklist",
    rs_tagger => "rs-tagger",
    rs_extractor => "rs-extractor",
    rs_reporter => "rs-reporter",
    rs_fixer => "rs-fixer",
    rs_scorer => "rs-scorer",
    rs_provider => "rs-provider",
    rs_provider_wire => "rs-provider-wire",
    rs_recipe => "rs-recipe",
    rs_binary_extractor => "rs-binary-extractor",
    ts_tagger => "ts-tagger",
    ts_extractor => "ts-extractor",
    ts_reporter => "ts-reporter",
    ts_fixer => "ts-fixer",
    ts_scorer => "ts-scorer",
    ts_provider => "ts-provider",
    ts_recipe => "ts-recipe",
    ts_binary_extractor => "ts-binary-extractor",
    py_tagger => "py-tagger",
    py_extractor => "py-extractor",
    py_reporter => "py-reporter",
    py_fixer => "py-fixer",
    py_scorer => "py-scorer",
    py_provider => "py-provider",
    py_recipe => "py-recipe",
    py_binary_extractor => "py-binary-extractor",
    py_admonitions => "py-admonitions",
    py_po_extractor => "py-po-extractor",
    py_counts_reporter => "py-counts-reporter",
    py_plain_words => "py-plain-words",
    py_reading_ease => "py-reading-ease",
    py_numbers_review => "py-numbers-review",
    py_ci_recipe => "py-ci-recipe",
    py_drawio_labels => "py-drawio-labels",
);

referees!(
    rs_tagger => "rs-tagger",
    rs_extractor => "rs-extractor",
    rs_reporter => "rs-reporter",
    rs_fixer => "rs-fixer",
    rs_scorer => "rs-scorer",
    rs_provider => "rs-provider",
    rs_recipe => "rs-recipe",
    rs_binary_extractor => "rs-binary-extractor",
    ts_tagger => "ts-tagger",
    ts_extractor => "ts-extractor",
    ts_reporter => "ts-reporter",
    ts_fixer => "ts-fixer",
    ts_scorer => "ts-scorer",
    ts_provider => "ts-provider",
    ts_recipe => "ts-recipe",
    ts_binary_extractor => "ts-binary-extractor",
    py_tagger => "py-tagger",
    py_extractor => "py-extractor",
    py_reporter => "py-reporter",
    py_fixer => "py-fixer",
    py_scorer => "py-scorer",
    py_provider => "py-provider",
    py_recipe => "py-recipe",
    py_binary_extractor => "py-binary-extractor",
    py_admonitions => "py-admonitions",
    py_po_extractor => "py-po-extractor",
    py_counts_reporter => "py-counts-reporter",
    py_plain_words => "py-plain-words",
    py_reading_ease => "py-reading-ease",
    py_numbers_review => "py-numbers-review",
    py_ci_recipe => "py-ci-recipe",
    py_drawio_labels => "py-drawio-labels",
);

managed!(
    py_tagger => "py-tagger",
    py_extractor => "py-extractor",
    py_reporter => "py-reporter",
    py_fixer => "py-fixer",
    py_scorer => "py-scorer",
    py_provider => "py-provider",
    py_recipe => "py-recipe",
    py_binary_extractor => "py-binary-extractor",
    py_admonitions => "py-admonitions",
    py_po_extractor => "py-po-extractor",
    py_counts_reporter => "py-counts-reporter",
    py_plain_words => "py-plain-words",
    py_reading_ease => "py-reading-ease",
    py_numbers_review => "py-numbers-review",
    py_ci_recipe => "py-ci-recipe",
    py_drawio_labels => "py-drawio-labels",
);
