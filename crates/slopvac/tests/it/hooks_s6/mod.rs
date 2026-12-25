//! Shared helpers for the hook wiring S6 contract tests (setup apply, design r3 sections 6.1
//! and 6.5, and the recipe rows of "Trust and routing").
//!
//! [`World`] builds a project with one or more code plugins. Each one runs
//! `fixtures/hooks/s6/recipe_plugin.py` and declares the recipe hooks that a test names, each
//! with its `harnesses` claim. A test sets each hook's plan ([`World::plan`]), runs
//! `slopvac setup ...`, and asserts on the exit code, the `error[<code>]` codes (the carrier
//! that config.md section 1.4.1 fixes), the project tree, the journal, and the plugin's own
//! spawn and request logs. Nothing in the binary is replaced.
//!
//! The display and `--list` tests read `slopvac setup --format json` ([`Run::json`]).
#![allow(
    dead_code,
    unreachable_pub,
    reason = "shared by more than one test binary, and each uses only part of it"
)]
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]
#![cfg(unix)]

use slopvac_fs::fork_fence::FencedCommand as _;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{Value, json};

const PLUGIN: &str = include_str!("../../fixtures/hooks/s6/recipe_plugin.py");

/// The marker lines of a managed block.
pub const BEGIN: &str = "<!-- slopvac:begin -->";
/// The end marker of a managed block.
pub const END: &str = "<!-- slopvac:end -->";

/// A managed block that holds `body`.
pub fn block(body: &str) -> String {
    format!("{BEGIN}\n{body}\n{END}\n")
}

/// One planned `write`.
pub fn write(path: &str, content: &str) -> Value {
    json!({"path": path, "action": "write", "content": content})
}

/// One planned `merge`.
pub fn merge(path: &str, content: &str) -> Value {
    json!({"path": path, "action": "merge", "content": content})
}

/// One planned `remove`.
pub fn remove(path: &str) -> Value {
    json!({"path": path, "action": "remove"})
}

/// One code plugin of a world.
#[derive(Clone)]
pub struct Plugin {
    id: String,
    hooks: Vec<(String, Vec<String>)>,
    network: bool,
    trusted: bool,
    try_trust: bool,
}

impl Plugin {
    /// A trusted plugin `id` with no hook yet.
    pub fn new(id: &str) -> Self {
        Self {
            id: id.to_owned(),
            hooks: Vec::new(),
            network: false,
            trusted: true,
            try_trust: false,
        }
    }

    /// Declare the recipe hook `hook` with the claim `harnesses`.
    #[must_use]
    pub fn recipe(mut self, hook: &str, harnesses: &[&str]) -> Self {
        self.hooks.push((
            hook.to_owned(),
            harnesses.iter().map(|h| (*h).to_owned()).collect(),
        ));
        self
    }

    /// Declare `network = true`.
    #[must_use]
    pub fn network(mut self) -> Self {
        self.network = true;
        self
    }

    /// Leave the plugin untrusted.
    #[must_use]
    pub fn untrusted(mut self) -> Self {
        self.trusted = false;
        self
    }

    /// Try to trust the plugin, and keep it untrusted when `plugins trust` refuses it.
    #[must_use]
    pub fn trust_if_loadable(mut self) -> Self {
        self.try_trust = true;
        self
    }

    fn hooks_json(&self) -> Value {
        Value::Array(
            self.hooks
                .iter()
                .map(|(id, h)| json!({"kind": "recipe", "id": id, "harnesses": h}))
                .collect(),
        )
    }

    fn manifest(&self, logs: &Path) -> String {
        let mut hooks = String::new();
        for (i, (id, harnesses)) in self.hooks.iter().enumerate() {
            if i > 0 {
                hooks.push_str(", ");
            }
            let claim: Vec<String> = harnesses.iter().map(|h| format!("\"{h}\"")).collect();
            write!(
                hooks,
                "{{ kind = \"recipe\", id = \"{id}\", harnesses = [{}] }}",
                claim.join(", ")
            )
            .unwrap();
        }
        format!(
            "schema_version = 3\nid = \"{id}\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             kind = \"code\"\n[provides]\n[plugin]\ncommand = \"bin/recipe\"\n\
             args = ['{logs}', '{id}', '{json}']\nnetwork = {net}\nhooks = [{hooks}]\n\
             features = {{ required = [], optional = [] }}\n",
            id = self.id,
            logs = logs.display(),
            json = self.hooks_json(),
            net = self.network,
        )
    }
}

/// The project config that lists `plugins` and allows the recipe hooks `recipes`, then
/// `extra`, verbatim.
pub fn config(plugins: &[&str], recipes: &[&str], extra: &str) -> String {
    let mut text = String::from("schema_version = 3\n");
    for id in plugins {
        write!(
            text,
            "\n[[plugins]]\nid = \"{id}\"\nsource = \"plugins/{id}\"\n"
        )
        .unwrap();
    }
    let listed: Vec<String> = recipes.iter().map(|r| format!("\"{r}\"")).collect();
    write!(text, "\n[hooks]\nrecipes = [{}]\n", listed.join(", ")).unwrap();
    text.push_str(extra);
    text
}

/// A Python 3 that runs with an empty environment, as a plugin child does.
fn python() -> PathBuf {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|dir| dir.join("python3"))
        .find(|cand| {
            Command::new(cand)
                .env_clear()
                .args(["-c", "import json"])
                .status_fenced()
                .is_ok_and(|s| s.success())
        })
        .expect("a python3 on PATH that runs with an empty environment")
}

/// What one `slopvac` run did.
pub struct Run {
    /// The exit code, `None` when a signal ended the process.
    pub code: Option<i32>,
    /// The `<code>` of every `error[<code>]:` line on standard error, in order.
    pub codes: Vec<String>,
    /// Standard output.
    pub stdout: String,
    /// Standard error, kept for the failure message of an assertion.
    pub stderr: String,
}

impl Run {
    fn new(out: &Output) -> Self {
        let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
        let codes = stderr
            .lines()
            .filter_map(|l| l.strip_prefix("error["))
            .filter_map(|l| l.split_once("]:"))
            .map(|(code, _)| code.to_owned())
            .collect();
        Self {
            code: out.status.code(),
            codes,
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr,
        }
    }

    /// The run exited 2 and printed `error[<want>]`.
    #[track_caller]
    pub fn assert_refused(&self, want: &str) {
        assert_eq!(self.code, Some(2), "want exit 2\n{}", self.stderr);
        assert!(
            self.codes.iter().any(|c| c == want),
            "want error[{want}], got {:?}\n{}",
            self.codes,
            self.stderr
        );
    }

    /// The run exited 0 and printed no error code.
    #[track_caller]
    pub fn assert_ok(&self) {
        assert_eq!(self.code, Some(0), "{}\n{}", self.stdout, self.stderr);
        assert!(self.codes.is_empty(), "{:?}\n{}", self.codes, self.stderr);
    }

    /// Standard output as the JSON document of `--format json`.
    #[track_caller]
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.stdout)
            .unwrap_or_else(|e| panic!("stdout is not JSON: {e}\n{}", self.stdout))
    }

    /// The lines of standard output that contain `needle`.
    pub fn lines_with(&self, needle: &str) -> Vec<&str> {
        self.stdout.lines().filter(|l| l.contains(needle)).collect()
    }
}

/// The `files` entry of `doc` for `path`.
#[track_caller]
pub fn file<'a>(doc: &'a Value, path: &str) -> &'a Value {
    let files = doc["files"].as_array().expect("files is an array");
    let hits: Vec<&Value> = files.iter().filter(|f| f["path"] == path).collect();
    assert_eq!(hits.len(), 1, "want one file entry for {path}: {doc}");
    hits[0]
}

/// Every regular file under `root` with its bytes, and every directory as `None`, by path
/// relative to `root`. Links are not followed.
pub fn tree(root: &Path) -> BTreeMap<String, Option<Vec<u8>>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Option<Vec<u8>>>) {
        for e in fs::read_dir(dir).unwrap().flatten() {
            let path = e.path();
            let rel = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            let meta = fs::symlink_metadata(&path).unwrap();
            if meta.is_dir() {
                walk(root, &path, out);
                out.insert(rel, None);
            } else {
                out.insert(rel, Some(fs::read(&path).unwrap_or_default()));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

/// A project with code plugins, a config, and per-user directories of its own.
pub struct World {
    dir: tempfile::TempDir,
    plugins: Vec<Plugin>,
    script: std::cell::RefCell<serde_json::Map<String, Value>>,
}

impl World {
    /// A world with `plugins` and the project config `config`. Each trusted plugin is
    /// locked in place and trusted through the CLI, as a user does.
    pub fn new(plugins: &[Plugin], config: &str) -> Self {
        let world = Self {
            dir: tempfile::tempdir().expect("tempdir"),
            plugins: plugins.to_vec(),
            script: std::cell::RefCell::default(),
        };
        let project = world.project();
        fs::create_dir_all(project.join(".slopvac")).unwrap();
        fs::create_dir_all(world.logs()).unwrap();
        let python = python();
        let mut lock = String::from("schema_version = 3\n");
        let mut listing = String::from("schema_version = 3\n");
        for p in plugins {
            let dir = project.join("plugins").join(&p.id);
            fs::create_dir_all(dir.join("bin")).unwrap();
            let script = dir.join("bin/recipe");
            fs::write(&script, format!("#!{}\n{PLUGIN}", python.display())).unwrap();
            fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
            fs::write(dir.join(".slopvac-exec"), "bin/recipe\n").unwrap();
            fs::write(dir.join("slopvac-plugin.toml"), p.manifest(&world.logs())).unwrap();
            let digest = slopvac_plugins::extract::tree_hash_as(
                &dir,
                slopvac_plugins::extract::ExecSource::Modes,
            )
            .unwrap();
            write!(
                lock,
                "\n[[plugins]]\nid = \"{id}\"\nkind = \"code\"\nversion = \"1.0.0\"\n\
                 slopvac_api = 1\nsource = \"plugins/{id}\"\ndigest = \"{digest}\"\n",
                id = p.id
            )
            .unwrap();
            write!(
                listing,
                "\n[[plugins]]\nid = \"{id}\"\nsource = \"plugins/{id}\"\n",
                id = p.id
            )
            .unwrap();
        }
        fs::write(project.join(".slopvac/plugins.lock"), lock).unwrap();
        // Trust under a config that names no hook table, so that building a world
        // does not depend on the feature under test.
        fs::write(project.join("slopvac.toml"), listing).unwrap();
        for p in plugins.iter().filter(|p| p.trusted) {
            let trust = world
                .slopvac()
                .args(["--offline", "plugins", "trust", &p.id])
                .output_fenced()
                .unwrap();
            assert!(
                trust.status.success() || p.try_trust,
                "trust {}: {}",
                p.id,
                String::from_utf8_lossy(&trust.stderr)
            );
        }
        fs::write(project.join("slopvac.toml"), config).unwrap();
        world
    }

    /// The project directory, where every command runs.
    pub fn project(&self) -> PathBuf {
        self.dir.path().join("project")
    }

    /// The directory the plugins log to.
    pub fn logs(&self) -> PathBuf {
        self.dir.path().join("logs")
    }

    /// The per-user home of every run.
    pub fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    /// `slopvac` in the project, with the per-user directories of this world.
    pub fn slopvac(&self) -> Command {
        let home = self.home();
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
            "SLOPVAC_TEST_SETUP_HOOK",
            "CI",
            "FORCE_COLOR",
            "CLICOLOR_FORCE",
        ] {
            cmd.env_remove(var);
        }
        cmd
    }

    /// `slopvac setup <args>` in the project.
    pub fn setup(&self, args: &[&str]) -> Run {
        Run::new(
            &self
                .slopvac()
                .arg("setup")
                .args(args)
                .output_fenced()
                .expect("run"),
        )
    }

    /// The plan the recipe hook `plugin`:`hook` returns from now on.
    pub fn plan(&self, plugin: &str, hook: &str, files: &[Value]) {
        let mut script = self.script.borrow_mut();
        let entry = script
            .entry(plugin.to_owned())
            .or_insert_with(|| json!({"plans": {}}));
        entry["plans"][hook] = Value::Array(files.to_vec());
        self.save(&script);
    }

    /// The hooks the `initialize` reply of `plugin` offers from now on.
    pub fn offer(&self, plugin: &str, hooks: Value) {
        let mut script = self.script.borrow_mut();
        let entry = script
            .entry(plugin.to_owned())
            .or_insert_with(|| json!({"plans": {}}));
        entry["offer_hooks"] = hooks;
        self.save(&script);
    }

    /// Make `plugin` send `n` unsolicited notifications when it receives `shutdown`.
    pub fn shutdown_noise(&self, plugin: &str, n: usize) {
        let mut script = self.script.borrow_mut();
        let entry = script
            .entry(plugin.to_owned())
            .or_insert_with(|| json!({"plans": {}}));
        entry["shutdown_noise"] = json!(n);
        self.save(&script);
    }

    fn save(&self, script: &serde_json::Map<String, Value>) {
        fs::write(
            self.logs().join("script.json"),
            Value::Object(script.clone()).to_string(),
        )
        .unwrap();
    }

    /// The params of every `recipe/plan` request that `plugin` received.
    pub fn requests(&self, plugin: &str) -> Vec<Value> {
        fs::read_to_string(self.logs().join(format!("{plugin}.requests")))
            .unwrap_or_default()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    /// How many times `plugin` started.
    pub fn spawns(&self, plugin: &str) -> usize {
        fs::read_to_string(self.logs().join(format!("{plugin}.spawns")))
            .map_or(0, |s| s.lines().count())
    }

    /// How many times any plugin of the world started.
    pub fn all_spawns(&self) -> usize {
        self.plugins.iter().map(|p| self.spawns(&p.id)).sum()
    }

    /// The project tree, without the plugin sources.
    pub fn tree(&self) -> BTreeMap<String, Option<Vec<u8>>> {
        let mut t = tree(&self.project());
        t.retain(|k, _| k != "plugins" && !k.starts_with("plugins/"));
        t
    }

    /// The text of a file of the project.
    pub fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.project().join(rel)).unwrap()
    }

    /// Whether a project path exists, links not followed.
    pub fn exists(&self, rel: &str) -> bool {
        fs::symlink_metadata(self.project().join(rel)).is_ok()
    }

    /// Write a file of the project, creating parents.
    pub fn put(&self, rel: &str, bytes: &str) {
        let path = self.project().join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    /// Every `(plugin, harness, path, state)` of every journal entry under the home.
    pub fn journal(&self) -> Vec<(String, String, String, String)> {
        fn find(dir: &Path, out: &mut Vec<PathBuf>) {
            let Ok(read) = fs::read_dir(dir) else { return };
            for e in read.flatten() {
                let path = e.path();
                if path.is_dir() {
                    find(&path, out);
                } else if path.extension().is_some_and(|x| x == "json")
                    && path
                        .parent()
                        .and_then(Path::file_name)
                        .is_some_and(|n| n == "setup-journal")
                {
                    out.push(path);
                }
            }
        }
        fn entries(v: &Value, out: &mut Vec<(String, String, String, String)>) {
            match v {
                Value::Object(m) => {
                    let s = |k: &str| m.get(k).and_then(Value::as_str).map(str::to_owned);
                    if let (Some(path), Some(state)) = (s("path"), s("state")) {
                        out.push((
                            s("plugin").unwrap_or_default(),
                            s("harness").unwrap_or_default(),
                            path,
                            state,
                        ));
                    }
                    m.values().for_each(|v| entries(v, out));
                }
                Value::Array(a) => a.iter().for_each(|v| entries(v, out)),
                _ => {}
            }
        }
        let mut files = Vec::new();
        find(&self.home(), &mut files);
        let mut out = Vec::new();
        for f in files {
            entries(
                &serde_json::from_slice(&fs::read(f).unwrap()).unwrap(),
                &mut out,
            );
        }
        out.sort();
        out
    }
}
