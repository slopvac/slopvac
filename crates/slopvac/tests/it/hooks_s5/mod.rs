//! Shared helpers for the hook wiring S5 contract tests (setup safety, design r3 sections 6.2
//! to 6.5).
//!
//! [`World`] builds a project with one trusted code plugin, `acme`, that offers the recipe hook
//! `zed` and answers `recipe/plan` with the plan a test writes ([`World::plan`]). Nothing in
//! the binary is replaced. A test runs `slopvac setup acme:zed ...` and asserts on the exit
//! code, the `error[<code>]` codes, the project tree, the plugin's request log and the
//! per-user journal.
//!
//! # The stage hook (an interface the builder must provide)
//!
//! The contract names a "stage hook" of `fsx` for races and stops (section 6.5, Tests) but not
//! its shape. These tests assume this one, set in the environment of the run:
//!
//! - `SLOPVAC_TEST_SETUP_HOOK=<absolute path of an executable>`;
//! - the host runs it synchronously as `<hook> <point> <project-relative path>` with the
//!   project root as its working directory, right after the named step has completed and, for
//!   a journal step, after the journal file is synced;
//! - exit status 0 lets the run go on; exit status 99 ends the process at once, as a crash
//!   would: no further filesystem step, no journal update, no cleanup;
//! - the hook environment has `SLOPVAC_TEST_SETUP_HOOK` removed, so a nested run never
//!   recurses.
//!
//! The points of a write (`write`, `merge`, `unmerge`), in order: `staged` (the temporary file
//! is written), `pending` (the entry is journalled), `guarded` (the identity guard passed),
//! `renamed` and `done`. The points of a removal, in order: `pending`, `guarded`, `unlinked`,
//! `pruned` and `deleted` (the entry is gone from the journal). Recovery runs the hook at no
//! point. The hook belongs in a test-only build path of the binary; the builder decides how.
//!
//! # The journal (the fields these tests read)
//!
//! `<state_dir>/setup-journal/<key>.json` holds entries. The tests read it as JSON and look
//! for objects that carry a string `path` and a string `state`, wherever they sit. The state
//! is `pending`, `done` or `abandoned`. The builder fixed the rest of the format in
//! `slopvac_agents::recipe` (module `journal`): `root` with `device`, `inode` and `path`, and
//! per entry `plugin`, `harness`, `trust_hash`, `action`, `before`, `staged` (`name`, `device`,
//! `inode`, `length`, `sha256`), `created_file`, `created_dirs` (`path`, `device`, `inode`) and
//! `prior`. The tests that name a field read it by that name.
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
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{Value, json};

const PLUGIN: &str = include_str!("../../fixtures/hooks/s5/recipe_plugin.py");

/// The marker lines of a managed block.
pub const BEGIN: &str = "<!-- slopvac:begin -->";
/// The end marker of a managed block.
pub const END: &str = "<!-- slopvac:end -->";

/// A managed block that holds `body`.
pub fn block(body: &str) -> String {
    format!("{BEGIN}\n{body}\n{END}\n")
}

/// One planned file operation.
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

/// The manifest of the plugin: one recipe hook, `zed`, for the harness `zed`, and the `env`
/// list `env` when it is not empty.
fn manifest(log_dir: &Path, harnesses: bool, env: &str) -> String {
    let claim = if harnesses {
        ", harnesses = [\"zed\"]"
    } else {
        ""
    };
    format!(
        "schema_version = 3\nid = \"acme\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
         kind = \"code\"\n[provides]\n[plugin]\ncommand = \"bin/recipe\"\n\
         args = ['{}']\nnetwork = false\n\
         hooks = [{{ kind = \"recipe\", id = \"zed\"{claim} }}]\n\
         features = {{ required = [], optional = [] }}\n{env}",
        log_dir.display()
    )
}

/// The default project config: the plugin is listed and its recipe hook is allowed.
pub const CONFIG: &str = "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\n\
    source = \"plugins/acme\"\n\n[hooks]\nrecipes = [\"acme:zed\"]\n";

/// The `env` line that grants the variables `names`, or nothing when there are none.
fn env_line(names: &[&str]) -> String {
    if names.is_empty() {
        return String::new();
    }
    let list: Vec<String> = names.iter().map(|n| format!("\"{n}\"")).collect();
    format!("env = [{}]\n", list.join(", "))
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
    /// The `<code>` of every `error[<code>]:` line on standard error, in order. The contract
    /// fixes this line as the carrier of an error code (config.md, section 1.4.1).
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

    /// The run exited with `code` and printed `error[<want>]`.
    #[track_caller]
    pub fn assert_refused(&self, want: &str) {
        assert_eq!(self.code, Some(2), "{}", self.stderr);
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
        assert_eq!(self.code, Some(0), "{}", self.stderr);
        assert!(self.codes.is_empty(), "{:?}", self.codes);
    }
}

/// The kind and content of one file system entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Node {
    /// A directory.
    Dir,
    /// A regular file and its bytes.
    File(Vec<u8>),
    /// A symbolic link and its target.
    Link(PathBuf),
    /// Anything else, a FIFO for example.
    Other,
}

/// Every entry under `root`, by path relative to it, links not followed.
pub fn tree(root: &Path) -> BTreeMap<String, Node> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Node>) {
        let mut entries: Vec<_> = fs::read_dir(dir).unwrap().map(|e| e.unwrap()).collect();
        entries.sort_by_key(fs::DirEntry::file_name);
        for e in entries {
            let path = e.path();
            let rel = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            let meta = fs::symlink_metadata(&path).unwrap();
            let node = if meta.is_symlink() {
                Node::Link(fs::read_link(&path).unwrap())
            } else if meta.is_dir() {
                walk(root, &path, out);
                Node::Dir
            } else if meta.is_file() {
                Node::File(fs::read(&path).unwrap())
            } else {
                Node::Other
            };
            out.insert(rel, node);
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

/// One journal entry, as far as the tests read it.
#[derive(Debug, Clone)]
pub struct Entry {
    /// The project-relative path of the entry.
    pub path: String,
    /// `pending`, `done` or `abandoned`.
    pub state: String,
    /// The whole object.
    pub raw: Value,
}

/// Every object under `value` that carries a string `path` and a string `state`.
fn entries_in(value: &Value, out: &mut Vec<Entry>) {
    match value {
        Value::Object(map) => {
            if let (Some(Value::String(path)), Some(Value::String(state))) =
                (map.get("path"), map.get("state"))
            {
                out.push(Entry {
                    path: path.clone(),
                    state: state.clone(),
                    raw: value.clone(),
                });
            }
            map.values().for_each(|v| entries_in(v, out));
        }
        Value::Array(items) => items.iter().for_each(|v| entries_in(v, out)),
        _ => {}
    }
}

/// A stage hook: the shell that runs at each named point. See the module documentation.
#[derive(Default)]
pub struct Hook {
    cases: Vec<(String, String, String)>,
}

impl Hook {
    /// A hook that only logs each call.
    pub fn new() -> Self {
        Self::default()
    }

    /// Run `shell` at `point` of `path`.
    #[must_use]
    pub fn on(mut self, point: &str, path: &str, shell: &str) -> Self {
        self.cases
            .push((point.to_owned(), path.to_owned(), shell.to_owned()));
        self
    }

    /// End the process right after `point` of `path`, as a crash would.
    #[must_use]
    pub fn stop_at(self, point: &str, path: &str) -> Self {
        self.on(point, path, "exit 99")
    }
}

/// A project with one trusted recipe plugin, a config, and per-user directories of its own.
pub struct World {
    dir: tempfile::TempDir,
    /// The variables the plugin is granted, with the value every run sets each to.
    tokens: Vec<(String, String)>,
}

impl World {
    /// A world with the default config.
    pub fn new() -> Self {
        Self::with_config(CONFIG)
    }

    /// A world whose project config is `config`.
    pub fn with_config(config: &str) -> Self {
        Self::build(config, &[])
    }

    /// A world whose plugin both the root config and the manifest grant `TOKEN`, which every run
    /// sets to `token`. The trust record covers the grant as the process sets it.
    pub fn granted(token: &str) -> Self {
        Self::granted_all(&[("TOKEN", token)])
    }

    /// A world whose plugin is granted each variable of `tokens` as [`World::granted`] grants
    /// `TOKEN`, and every run sets it to its value.
    pub fn granted_all(tokens: &[(&str, &str)]) -> Self {
        let names: Vec<&str> = tokens.iter().map(|(n, _)| *n).collect();
        let config = format!(
            "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nsource = \"plugins/acme\"\n{}\n\
             [hooks]\nrecipes = [\"acme:zed\"]\n",
            env_line(&names)
        );
        Self::build(&config, tokens)
    }

    fn build(config: &str, tokens: &[(&str, &str)]) -> Self {
        let world = Self {
            dir: tempfile::tempdir().expect("tempdir"),
            tokens: tokens
                .iter()
                .map(|(n, v)| ((*n).to_owned(), (*v).to_owned()))
                .collect(),
        };
        let names: Vec<&str> = tokens.iter().map(|(n, _)| *n).collect();
        let env = env_line(&names);
        let project = world.project();
        let plugin = project.join("plugins/acme");
        fs::create_dir_all(plugin.join("bin")).unwrap();
        fs::create_dir_all(project.join(".slopvac")).unwrap();
        fs::create_dir_all(world.logs()).unwrap();
        fs::create_dir_all(world.outside()).unwrap();
        fs::write(project.join("slopvac.toml"), config).unwrap();
        let script = plugin.join("bin/recipe");
        fs::write(&script, format!("#!{}\n{PLUGIN}", python().display())).unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(plugin.join(".slopvac-exec"), "bin/recipe\n").unwrap();
        // Sync and trust with a config that names no hook table, so that the setup of a world
        // does not depend on the feature under test. The manifest declares the `harnesses`
        // claim of section 4.3 first. A build that does not know the key refuses it, and the
        // world then falls back to a manifest without it.
        fs::write(
            project.join("slopvac.toml"),
            format!(
                "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nsource = \"plugins/acme\"\n{env}"
            ),
        )
        .unwrap();
        let trusted = [true, false].into_iter().any(|harnesses| {
            fs::write(
                plugin.join("slopvac-plugin.toml"),
                manifest(&world.logs(), harnesses, &env),
            )
            .unwrap();
            let digest = slopvac_plugins::extract::tree_hash_as(
                &plugin,
                slopvac_plugins::extract::ExecSource::Modes,
            )
            .unwrap();
            fs::write(
                project.join(".slopvac/plugins.lock"),
                format!(
                    "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nkind = \"code\"\n\
                     version = \"1.0.0\"\nslopvac_api = 1\nsource = \"plugins/acme\"\n\
                     digest = \"{digest}\"\n"
                ),
            )
            .unwrap();
            world.trust()
        });
        assert!(trusted, "the plugin cannot be synced and trusted");
        fs::write(project.join("slopvac.toml"), config).unwrap();
        world
    }

    /// The project directory, where every command runs.
    pub fn project(&self) -> PathBuf {
        self.dir.path().join("project")
    }

    /// The directory the plugin logs to.
    pub fn logs(&self) -> PathBuf {
        self.dir.path().join("logs")
    }

    /// A directory beside the project that no plan may touch.
    pub fn outside(&self) -> PathBuf {
        self.dir.path().join("outside")
    }

    /// The per-user home of every run.
    pub fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    /// `slopvac` in `cwd`, with the per-user directories of this world.
    pub fn command_in(&self, cwd: &Path) -> Command {
        let home = self.home();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_slopvac"));
        cmd.current_dir(cwd)
            .env("SLOPVAC_NO_UPDATE_CHECK", "1")
            .env("HOME", &home)
            .env("XDG_CACHE_HOME", home.join("cache"))
            .env("XDG_CONFIG_HOME", home.join("config"))
            .env("XDG_DATA_HOME", home.join("data"))
            .env("XDG_STATE_HOME", home.join("state"))
            .env("NO_COLOR", "1");
        cmd.env_remove("TOKEN");
        for (name, value) in &self.tokens {
            cmd.env(name, value);
        }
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

    /// `slopvac` in the project.
    pub fn slopvac(&self) -> Command {
        self.command_in(&self.project())
    }

    /// Sync the plugin in place and record the user's trust in it. Whether both worked.
    fn trust(&self) -> bool {
        self.trust_in(&self.project())
    }

    /// Sync the plugin in place in the checkout at `cwd` and record the user's trust in it, as
    /// the user does for a checkout of their own. Whether both worked.
    pub fn trust_in(&self, cwd: &Path) -> bool {
        let sync = self
            .command_in(cwd)
            .args(["--offline", "plugins", "sync"])
            .output_fenced();
        let trust = self
            .command_in(cwd)
            .args(["--offline", "plugins", "trust", "acme"])
            .output_fenced();
        sync.is_ok_and(|o| o.status.success()) && trust.is_ok_and(|o| o.status.success())
    }

    /// The plan the plugin returns for its next requests.
    pub fn plan(&self, files: &[Value]) {
        fs::write(
            self.logs().join("script.json"),
            json!({ "files": files }).to_string(),
        )
        .unwrap();
    }

    /// The params of every `recipe/plan` request the plugin received.
    pub fn requests(&self) -> Vec<Value> {
        fs::read_to_string(self.logs().join("requests"))
            .unwrap_or_default()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    /// How many times the plugin process started.
    pub fn spawns(&self) -> usize {
        fs::read_to_string(self.logs().join("spawns")).map_or(0, |s| s.lines().count())
    }

    /// `slopvac setup acme:zed <args>` in the project.
    pub fn setup(&self, args: &[&str]) -> Run {
        self.setup_in(&self.project(), args, None)
    }

    /// `slopvac setup acme:zed <args>` in `cwd`, with the stage hook `hook` when it is given.
    pub fn setup_in(&self, cwd: &Path, args: &[&str], hook: Option<&Hook>) -> Run {
        let mut cmd = self.command_in(cwd);
        cmd.args(["setup", "acme:zed"]).args(args);
        if let Some(hook) = hook {
            cmd.env("SLOPVAC_TEST_SETUP_HOOK", self.write_hook(hook));
        }
        Run::new(&cmd.output_fenced().expect("run"))
    }

    /// `slopvac setup acme:zed <args>` in the project, with the stage hook `hook`.
    pub fn setup_hooked(&self, args: &[&str], hook: &Hook) -> Run {
        self.setup_in(&self.project(), args, Some(hook))
    }

    /// The calls the stage hook received, as `<point> <path>`, in order.
    pub fn hook_calls(&self) -> Vec<String> {
        fs::read_to_string(self.logs().join("hook-calls"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// Write the hook script and return its path. Each call is logged, then the cases run.
    /// The script also exports `NESTED`, a command line that runs `slopvac` with this world's
    /// directories and no hook.
    fn write_hook(&self, hook: &Hook) -> PathBuf {
        use std::fmt::Write as _;
        let home = self.home();
        let mut text = String::from("#!/bin/sh\n");
        writeln!(text, "cd '{}'", self.project().display()).unwrap();
        writeln!(
            text,
            "echo \"$1 $2\" >> '{}'",
            self.logs().join("hook-calls").display()
        )
        .unwrap();
        writeln!(
            text,
            "nested() {{ env -u SLOPVAC_TEST_SETUP_HOOK SLOPVAC_NO_UPDATE_CHECK=1 \
             HOME='{h}' XDG_CACHE_HOME='{h}/cache' XDG_CONFIG_HOME='{h}/config' \
             XDG_DATA_HOME='{h}/data' XDG_STATE_HOME='{h}/state' NO_COLOR=1 '{bin}' \"$@\"; }}",
            h = home.display(),
            bin = env!("CARGO_BIN_EXE_slopvac"),
        )
        .unwrap();
        text.push_str("case \"$1:$2\" in\n");
        for (point, path, shell) in &hook.cases {
            writeln!(text, "'{point}:{path}')\n{shell}\n;;").unwrap();
        }
        text.push_str("esac\nexit 0\n");
        let path = self.logs().join("stage-hook.sh");
        fs::write(&path, text).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    /// Every journal file, under any state directory of this world.
    pub fn journal_files(&self) -> Vec<PathBuf> {
        fn find(dir: &Path, out: &mut Vec<PathBuf>) {
            let Ok(read) = fs::read_dir(dir) else { return };
            for e in read.flatten() {
                let path = e.path();
                if path.is_dir() {
                    if path.file_name().is_some_and(|n| n == "setup-journal") {
                        for j in fs::read_dir(&path).unwrap().flatten() {
                            if j.path().extension().is_some_and(|x| x == "json") {
                                out.push(j.path());
                            }
                        }
                    } else {
                        find(&path, out);
                    }
                }
            }
        }
        let mut out = Vec::new();
        find(&self.home(), &mut out);
        out.sort();
        out
    }

    /// Every entry of every journal file.
    pub fn journal(&self) -> Vec<Entry> {
        let mut out = Vec::new();
        for file in self.journal_files() {
            let value: Value = serde_json::from_slice(&fs::read(&file).unwrap())
                .unwrap_or_else(|e| panic!("{} is not JSON: {e}", file.display()));
            entries_in(&value, &mut out);
        }
        out
    }

    /// The state of the journal entry of `path`, `None` when there is none.
    pub fn state_of(&self, path: &str) -> Option<String> {
        self.journal()
            .into_iter()
            .find(|e| e.path == path)
            .map(|e| e.state)
    }

    /// The text of a file of the project.
    pub fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.project().join(rel)).unwrap()
    }

    /// Whether a project path exists, links not followed.
    pub fn exists(&self, rel: &str) -> bool {
        fs::symlink_metadata(self.project().join(rel)).is_ok()
    }

    /// The project tree.
    pub fn tree(&self) -> BTreeMap<String, Node> {
        tree(&self.project())
    }

    /// The `(device, inode)` of a project path.
    pub fn identity(&self, rel: &str) -> (u64, u64) {
        let meta = fs::symlink_metadata(self.project().join(rel)).unwrap();
        (meta.dev(), meta.ino())
    }

    /// Write a file of the project, creating parents.
    pub fn put(&self, rel: &str, bytes: &str) {
        let path = self.project().join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
}
