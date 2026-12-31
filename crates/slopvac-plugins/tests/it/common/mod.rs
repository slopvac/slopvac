//! Shared helpers for the host tests: a scripted fake plugin and test gates.
#![allow(
    dead_code,
    unreachable_pub,
    missing_docs,
    reason = "test support: each test binary uses a subset of the helpers; test support: items are shared across test binaries; test crate: nothing public to document"
)]

use slopvac_fs::fork_fence::FencedCommand as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use slopvac_plugins::hooks::Document;
use slopvac_plugins::launch::Launcher;
use slopvac_plugins::protocol::{FeatureSet, HookDecl};
use slopvac_plugins::{
    HookKind, HostConfig, Launch, Plugin, PluginDeclaration, PluginError, PluginSpec, SpawnGate,
    StartError, Timeouts,
};

/// Stands in for the plugin loader's manifest reader, which this crate cannot depend on. The
/// fixture manifests write `runtime`, `python` and `command` each on a line of their own as
/// `key = "value"`, so a line scan finds them. Bytes without `schema_version = 3` and a
/// `runtime` that is not `native` or `python` are refused, as the plugin loader refuses them. It reads no `args`: the environment build and its
/// status key on the request alone. The plugin loader's own tests hold the real reader to the
/// contract (`slopvac-plugin-loader/tests/python_runtime.rs`).
#[derive(Debug)]
pub struct FixtureManifests;

impl slopvac_plugins::pyenv::ManifestReader for FixtureManifests {
    fn python_runtime(
        &self,
        manifest: &[u8],
    ) -> slopvac_plugins::pyenv::RuntimeResult<Option<slopvac_plugins::pyenv::PythonRuntime>> {
        use slopvac_plugins::pyenv::{PythonRuntime, RuntimeError};
        let text = std::str::from_utf8(manifest).map_err(|_| RuntimeError::Invalid)?;
        let value = |key: &str| {
            text.lines().find_map(|line| {
                let rest = line.strip_prefix(key)?.trim_start().strip_prefix('=')?;
                Some(rest.trim().strip_prefix('"')?.strip_suffix('"')?.to_owned())
            })
        };
        // Every fixture manifest has this line, so bytes without it are not a manifest.
        if !text.lines().any(|line| line.trim() == "schema_version = 3") {
            return Err(RuntimeError::Invalid);
        }
        let has_runtime = text.lines().any(|line| line.starts_with("runtime"));
        match value("runtime").as_deref() {
            Some("python") => {}
            Some("native") => return Ok(None),
            None if !has_runtime => return Ok(None),
            _ => return Err(RuntimeError::Invalid),
        }
        let python = value("python").ok_or(RuntimeError::Invalid)?;
        let command = value("command").ok_or(RuntimeError::Invalid)?;
        PythonRuntime::from_parts(&python, &command, &[]).map(Some)
    }
}

/// A manifest for a native code plugin whose tree has none on disk.
pub const NATIVE_MANIFEST: &str = "schema_version = 3\nid = \"fake\"\nversion = \"1.0.0\"\nslopvac_api = 1\nkind = \"code\"\n\n[plugin]\ncommand = \"plugin.py\"\nnetwork = false\nhooks = []\nfeatures = { required = [], optional = [] }\n";

/// Pin each key of `pins` in the trust store in the state directory `state`, as `plugins pin`
/// records it, and return the key policy that a run reads from that store. A run checks the
/// store's pins again before it publishes, so a fixture's policy comes from the store.
pub fn pinned_in_store(
    state: &Path,
    pins: &[(
        slopvac_plugins::sign::PinScope,
        slopvac_plugins::sign::PublicKey,
    )],
) -> slopvac_plugins::sign::KeyPolicy {
    let store = slopvac_plugins::trust::TrustStore::open(state);
    for (scope, key) in pins {
        store.pin_key(scope, key, "2026-11-01T00:00:00Z").unwrap();
    }
    slopvac_plugins::sign::KeyPolicy {
        pinned: store.pinned_map().unwrap(),
        ..slopvac_plugins::sign::KeyPolicy::default()
    }
}

/// The manifest bytes of the fixture tree at `root`: the file when it exists, a native manifest
/// when it is absent, and a failed setup for any other error.
pub fn manifest_of(root: &Path) -> Vec<u8> {
    match std::fs::read(root.join("slopvac-plugin.toml")) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => NATIVE_MANIFEST.as_bytes().to_vec(),
        Err(e) => panic!("cannot read the fixture manifest: {e}"),
    }
}

/// A plugin manifest that meets the manifest schema: plugin `id` at `version`, of `kind`
/// (`data` or `code`). A code manifest runs the program `plugin` natively, with no hooks.
pub fn plugin_manifest(id: &str, version: &str, kind: &str) -> String {
    let mut text = format!(
        "schema_version = 3\nid = \"{id}\"\nversion = \"{version}\"\nslopvac_api = 1\nkind = \"{kind}\"\n"
    );
    if kind == "code" {
        text.push_str(
            "\n[plugin]\ncommand = \"plugin\"\nnetwork = false\nhooks = []\n\
             features = { required = [], optional = [] }\n",
        );
    }
    text
}

// Fixed-answer gates for the host protocol tests; the trust gate is tested in trust.rs.
pub struct Allow;
impl SpawnGate for Allow {
    fn check(&self, spec: &PluginSpec) -> Result<Launch, PluginError> {
        Ok(Launch::as_named(spec))
    }
}

pub struct Deny(pub PluginError);
impl SpawnGate for Deny {
    fn check(&self, _: &PluginSpec) -> Result<Launch, PluginError> {
        Err(self.0.clone())
    }
}

pub fn python() -> PathBuf {
    let path = std::env::var_os("PATH").unwrap_or_default();
    for dir in std::env::split_paths(&path) {
        let cand = dir.join("python3");
        // The plugin runs with a scrubbed environment, so the interpreter must too.
        let ok = Command::new(&cand)
            .env_clear()
            .args(["-c", "import json, subprocess"])
            .status_fenced()
            .is_ok_and(|s| s.success());
        if ok {
            return cand;
        }
    }
    panic!("no usable python3 on PATH");
}

/// The oldest Python the SDK supports.
pub const SDK_PYTHON: (u32, u32) = (3, 11);

/// A `python3` that can run the Python SDK, or `None` when the local one is too old.
///
/// Only a version the probe reads may skip: a probe that fails panics. In CI (`CI` set) an old
/// Python panics too, so the SDK tests never skip there. Outside CI the skip prints why.
pub fn sdk_python() -> Option<PathBuf> {
    let py = python();
    let out = Command::new(&py)
        .env_clear()
        .args(["-c", "import sys; print(*sys.version_info[:2])"])
        .output_fenced()
        .unwrap_or_else(|e| panic!("running {}: {e}", py.display()));
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{} -c failed: {}",
        py.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    let mut parts = text.split_whitespace().map(str::parse::<u32>);
    let version = match (parts.next(), parts.next(), parts.next()) {
        (Some(Ok(major)), Some(Ok(minor)), None) => (major, minor),
        _ => panic!("{} printed an unreadable version: {text:?}", py.display()),
    };
    if version >= SDK_PYTHON {
        return Some(py);
    }
    let why = format!(
        "{} is Python {}.{}; the SDK needs {}.{} or later",
        py.display(),
        version.0,
        version.1,
        SDK_PYTHON.0,
        SDK_PYTHON.1
    );
    assert!(
        std::env::var_os("CI").is_none(),
        "{why}: CI must run the SDK tests"
    );
    #[expect(
        clippy::print_stderr,
        reason = "a local skip must say why on the test output"
    )]
    {
        eprintln!("skipped: {why}");
    }
    None
}

/// The Python SDK package as installed in the repository's uv environment: the directory that
/// `import slopvac_plugin` resolves to, with the native module `_core` the build put beside the
/// Python sources and the schemas a wheel vendors. A plugin tree carries a copy of it.
///
/// In CI (`CI` set) the nextest setup script `build-plugin-py-env` has built that environment
/// (`.config/nextest.toml`), so this reads `.venv` and panics when the build left no importable
/// SDK. Outside CI it asks `uv run`, which builds the native module when it is stale, and a
/// machine without uv skips with a note.
pub fn installed_sdk() -> Option<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let probe = "import os, slopvac_plugin._core as c; print(os.path.dirname(c.__file__))";
    let found = if std::env::var_os("CI").is_some() {
        let venv = root.join(".venv/bin/python");
        let out = Command::new(&venv)
            .args(["-c", probe])
            .output_fenced()
            .unwrap_or_else(|e| panic!("the setup script built no {}: {e}", venv.display()));
        assert!(
            out.status.success(),
            "{} has no importable SDK: {}",
            venv.display(),
            String::from_utf8_lossy(&out.stderr)
        );
        out
    } else {
        let out = Command::new("uv")
            .args(["run", "-q", "--locked", "--extra", "dev", "--all-packages"])
            .args(["python", "-c", probe])
            .current_dir(&root)
            .output_fenced()
            .ok()
            .filter(|o| o.status.success());
        let Some(out) = out else {
            #[expect(
                clippy::print_stderr,
                reason = "a local skip must say why on the test output"
            )]
            {
                eprintln!("skipped: no uv environment with the SDK's native module");
            }
            return None;
        };
        out
    };
    let dir = PathBuf::from(String::from_utf8(found.stdout).unwrap().trim());
    assert!(
        dir.join("schemas/plugin-protocol.schema.json").is_file(),
        "{}",
        dir.display()
    );
    Some(dir)
}

pub fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake_plugin.py")
}

pub fn decl() -> PluginDeclaration {
    PluginDeclaration {
        network: false,
        hooks: vec![
            HookDecl::new("tagger", "main"),
            HookDecl::new("fixer", "main"),
        ],
        features: FeatureSet::default(),
    }
}

/// Every hook kind with id `main`, declared in the manifest.
pub fn decl_all() -> PluginDeclaration {
    PluginDeclaration {
        network: false,
        hooks: all_hooks(),
        features: FeatureSet::default(),
    }
}

/// Every hook kind with id `main`. A `binary-extractor` hook must list its formats, so it
/// reads `docx`.
fn all_hooks() -> Vec<HookDecl> {
    HookKind::ALL
        .iter()
        .map(|k| HookDecl {
            formats: if *k == HookKind::BinaryExtractor {
                vec!["docx".to_owned()]
            } else {
                Vec::new()
            },
            ..HookDecl::new(k.as_str(), "main")
        })
        .collect()
}

/// Initialize overrides that offer every hook kind with id `main`.
pub fn offer_all() -> Value {
    json!({"capabilities": {"hooks": all_hooks()}})
}

pub fn spec_with(
    mode: &str,
    overrides: &Value,
    pidfile: Option<&Path>,
    declaration: PluginDeclaration,
) -> PluginSpec {
    let mut args = vec![
        fixture().display().to_string(),
        mode.to_owned(),
        overrides.to_string(),
    ];
    if let Some(p) = pidfile {
        args.push(p.display().to_string());
    }
    PluginSpec {
        name: "fake".into(),
        program: python(),
        args,
        cwd: std::env::temp_dir(),
        declaration,
        path_env: "/usr/bin:/bin".into(),
        env: vec![("ALLOWED_VAR".into(), "1".into())],
    }
}

pub fn spec(mode: &str) -> PluginSpec {
    spec_with(mode, &json!({}), None, decl())
}

/// `spec` with no variable granted, so the host keeps the plugin's standard error for its
/// exit message and its debug log (plugin-protocol.md, section 7).
pub fn bare(spec: PluginSpec) -> PluginSpec {
    PluginSpec {
        env: Vec::new(),
        ..spec
    }
}

/// Start the fake plugin in `mode` with no variable granted.
pub fn start_bare(mode: &str) -> Plugin {
    Plugin::start(&bare(spec(mode)), &cfg(), &Allow).expect("plugin starts")
}

/// The launcher binary of this package, which the tests' plugins start through.
pub fn launcher() -> Launcher {
    Launcher::Program(env!("CARGO_BIN_EXE_slopvac-plugin-launcher").into())
}

/// Timers far above anything a healthy test needs, so load cannot fire them.
pub fn cfg() -> HostConfig {
    HostConfig {
        timeouts: Timeouts {
            initialize: Duration::from_secs(30),
            hook: Duration::from_secs(30),
            provider: Duration::from_secs(30),
            cancel_grace: Duration::from_secs(10),
            shutdown: Duration::from_secs(10),
            exit: Duration::from_secs(10),
            ..Timeouts::default()
        },
        launcher: launcher(),
        ..HostConfig::default()
    }
}

/// Short timers, for tests where a timer must fire against a plugin that hangs.
pub fn tight() -> HostConfig {
    HostConfig {
        timeouts: Timeouts {
            initialize: Duration::from_secs(30),
            hook: Duration::from_millis(800),
            provider: Duration::from_secs(2),
            cancel_grace: Duration::from_millis(400),
            shutdown: Duration::from_millis(500),
            exit: Duration::from_millis(500),
            ..Timeouts::default()
        },
        launcher: launcher(),
        ..HostConfig::default()
    }
}

/// `c` with a teardown that leaves every process outside the plugin's group
/// running: the table helper prints nothing, which the host refuses, so the
/// walk finds no descendant, and the launcher gets no time to clear what is
/// left below it.
pub fn blind_teardown(mut c: HostConfig) -> HostConfig {
    c.process_table = Some(slopvac_plugins::process::TableSource {
        program: "/bin/true".into(),
        args: Vec::new(),
        deadline: Duration::from_secs(2),
        max_held: 1024,
        signals: None,
    });
    c.launcher_sweep = Duration::ZERO;
    c
}

/// A bound for "the host did not hang": the hanging fixtures sleep 300 s.
pub const NO_HANG: Duration = Duration::from_secs(30);

pub fn start(mode: &str) -> Plugin {
    Plugin::start(&spec(mode), &cfg(), &Allow).expect("plugin starts")
}

pub fn docs(n: usize) -> Vec<Document> {
    (0..n)
        .map(|i| Document {
            id: format!("d{i}"),
            text: format!("text {i}"),
            media_type: None,
            path: None,
        })
        .collect()
}

/// An error with a stable `slopvac_code`.
pub trait Coded: std::fmt::Debug {
    fn coded(&self) -> &str;
}

impl Coded for PluginError {
    fn coded(&self) -> &str {
        self.slopvac_code()
    }
}

impl Coded for StartError {
    fn coded(&self) -> &str {
        self.error.slopvac_code()
    }
}

pub fn code<T: std::fmt::Debug, E: Coded>(r: &Result<T, E>) -> String {
    r.as_ref()
        .expect_err("expected an error")
        .coded()
        .to_owned()
}

/// Whether a process with id `pid` exists, a zombie included, from a signal-0
/// probe. Only "no such process" reads as gone: any other answer fails the
/// test, so a probe that cannot run never passes for a dead process.
pub fn alive(pid: i32) -> bool {
    let Some(target) = rustix::process::Pid::from_raw(pid) else {
        panic!("cannot probe process {pid}: not a process id");
    };
    match rustix::process::test_kill_process(target) {
        Ok(()) => true,
        Err(rustix::io::Errno::SRCH) => false,
        Err(e) => panic!("cannot probe process {pid}: {e}"),
    }
}

pub fn wait_gone(pids: &[i32]) -> bool {
    wait_gone_within(pids, Duration::from_secs(10))
}

pub fn wait_gone_within(pids: &[i32], limit: Duration) -> bool {
    let end = Instant::now() + limit;
    while Instant::now() < end {
        if pids.iter().all(|&p| !alive(p)) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

/// Kill processes the host leaves running on purpose, so no test leaks them.
pub fn end(pids: &[i32]) {
    for p in pids {
        let _ = Command::new("kill")
            .args(["-9", &p.to_string()])
            .status_fenced();
    }
}

/// Ends `pids` when it drops during a panic, so a failed probe or check never
/// skips the test's own process cleanup. A test that runs to its end cleans
/// up as before, so the guard changes nothing on that path.
#[must_use = "the guard ends the processes only while it is held"]
pub struct EndOnPanic(pub Vec<i32>);

impl EndOnPanic {
    /// Ends the guard's duty once the test has ended its processes itself, so
    /// a later failed check never signals an id that another process may hold.
    pub fn disarm(mut self) {
        self.0.clear();
    }
}

impl Drop for EndOnPanic {
    fn drop(&mut self) {
        if std::thread::panicking() {
            end(&self.0);
        }
    }
}

/// A child that the test spawned and owns. Its id stays bound to it until
/// the reap, so `finish` and the drop, on unwind too, signal only this child,
/// and nothing signals it after the reap.
pub struct OwnedChild(Option<std::process::Child>);

impl OwnedChild {
    pub fn new(child: std::process::Child) -> Self {
        Self(Some(child))
    }

    /// The child, until `finish` reaps it.
    pub fn get_mut(&mut self) -> &mut std::process::Child {
        self.0
            .as_mut()
            .expect("the child is held until it is reaped")
    }

    /// Kill and reap the child now. `kill` succeeds on a child that has
    /// exited already, so any error from it or from the reap fails the test.
    /// A second call does nothing.
    pub fn finish(&mut self) {
        if let Some(mut child) = self.0.take() {
            child.kill().expect("cannot kill the owned child");
            child.wait().expect("cannot reap the owned child");
        }
    }
}

impl Drop for OwnedChild {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            // Best effort: the drop runs when the test did not call `finish`,
            // which is on unwind, where the test has failed already and a
            // second panic would abort the whole run.
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Split a fixture's pids, where `pids[0]` is in the plugin's process group and
/// the rest left it, into those the host kills and those it only reports.
/// Only Linux binds a process outside the group to its id (a pidfd). Without a
/// pidfd, on Linux too, the host leaves it to the test to end (residual risk R2).
pub fn reach(pids: &[i32]) -> (&[i32], &[i32]) {
    pids.split_at(if cfg!(target_os = "linux") {
        pids.len()
    } else {
        1
    })
}

pub fn pids_from(file: &Path) -> Vec<i32> {
    pids_n(file, 2)
}

pub fn pids_n(file: &Path, n: usize) -> Vec<i32> {
    let end = Instant::now() + Duration::from_secs(20);
    while Instant::now() < end {
        if let Ok(s) = std::fs::read_to_string(file) {
            let v: Vec<i32> = s.lines().filter_map(|l| l.parse().ok()).collect();
            if v.len() == n {
                return v;
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("pid file not written");
}

/// Wait for a marker file that a fixture creates.
pub fn wait_for_file(file: &Path) {
    let end = Instant::now() + Duration::from_secs(20);
    while !file.exists() {
        assert!(Instant::now() < end, "{} never appeared", file.display());
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The messages the fixture received, from `<pidfile>.log`.
pub fn received(pidfile: &Path) -> Vec<Value> {
    let log = log_path(pidfile);
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

pub fn log_path(pidfile: &Path) -> PathBuf {
    let mut p = pidfile.as_os_str().to_owned();
    p.push(".log");
    PathBuf::from(p)
}

/// Wait until the fixture has received a message with `method`.
pub fn wait_received(pidfile: &Path, method: &str) {
    let end = Instant::now() + Duration::from_secs(20);
    while !received(pidfile).iter().any(|m| m["method"] == method) {
        assert!(Instant::now() < end, "`{method}` never arrived");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A scratch directory that is removed when the guard drops. It derefs to its path.
pub struct ScratchDir(tempfile::TempDir);

impl std::ops::Deref for ScratchDir {
    type Target = Path;
    fn deref(&self) -> &Path {
        self.0.path()
    }
}

/// A fresh directory under the temp directory, removed when the guard drops.
pub fn scratch(name: &str) -> ScratchDir {
    ScratchDir(
        tempfile::Builder::new()
            .prefix(&format!("slopvac-plugins-{name}-"))
            .tempdir()
            .unwrap(),
    )
}

#[cfg(unix)]
pub mod fake_uv;

#[cfg(unix)]
mod owner;
#[cfg(target_os = "linux")]
#[allow(
    unused_imports,
    reason = "test support: each test binary uses a subset of the helpers"
)]
pub use owner::Held;
#[cfg(unix)]
#[allow(
    unused_imports,
    reason = "test support: each test binary uses a subset of the helpers"
)]
pub use owner::{Marker, NO_PIDFD_OPT_OUT, OWNER_VAR, Owner, no_pidfd_verdict, skip_without_pidfd};

#[cfg(target_os = "linux")]
mod bound;
#[cfg(target_os = "linux")]
#[allow(
    unused_imports,
    reason = "test support: each test binary uses a subset of the helpers"
)]
pub use bound::EndBound;
