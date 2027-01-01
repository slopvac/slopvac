//! Shared helpers for the hook-wiring S2 contract tests (tagger, extractor, scorer).
//!
//! A [`World`] is a project with one trusted-on-demand code plugin, `acme`, run through the
//! installed `slopvac` binary. The plugin is `fixtures/hooks/s2/plugin.py`. It answers each
//! request from a script the test writes (`World::script`) and records every `tagger/tag`,
//! `extractor/extract` and `scorer/score` request, so a test asserts on the plugin's own
//! request log and on `--format json` output, never on parsed text.
//!
//! The plugin ships one category file with three rules (see [`FREE`], [`WORD`] and [`SWAP`]).
#![allow(
    dead_code,
    unreachable_pub,
    reason = "shared by the S2 test binaries, and each uses only part of it"
)]
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use slopvac_fs::fork_fence::FencedCommand as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{Value, json};

const PLUGIN: &str = include_str!("../../fixtures/hooks/s2/plugin.py");

/// A word that only the `gated` rule matches. The rule runs only in the `acme-sentinel`
/// context.
pub const WORD: &str = "zorbleflux";
/// A word that the ungated `free` rule matches.
pub const FREE: &str = "quuxblat";
/// A word that the `swap` substitution rule flags, with the replacement `gronkfixed`.
pub const SWAP: &str = "gronkfizz";

/// One hook the plugin's manifest declares.
#[derive(Clone)]
pub struct Hook {
    kind: &'static str,
    id: String,
    /// The manifest claim: its key (`tags` or `suffixes`) and values.
    claim: Option<(&'static str, Vec<String>)>,
}

/// A tagger hook `id` that may emit `tags`.
pub fn tagger(id: &str, tags: &[&str]) -> Hook {
    Hook {
        kind: "tagger",
        id: id.to_owned(),
        claim: Some(("tags", tags.iter().map(|t| (*t).to_owned()).collect())),
    }
}

/// An extractor hook `id` that reads `suffixes`.
pub fn extractor(id: &str, suffixes: &[&str]) -> Hook {
    Hook {
        kind: "extractor",
        id: id.to_owned(),
        claim: Some((
            "suffixes",
            suffixes.iter().map(|t| (*t).to_owned()).collect(),
        )),
    }
}

/// A scorer hook `id`.
pub fn scorer(id: &str) -> Hook {
    Hook {
        kind: "scorer",
        id: id.to_owned(),
        claim: None,
    }
}

/// A reporter hook `id`.
pub fn reporter(id: &str) -> Hook {
    Hook {
        kind: "reporter",
        id: id.to_owned(),
        claim: None,
    }
}

impl Hook {
    fn toml(&self) -> String {
        let mut out = format!("{{ kind = \"{}\", id = \"{}\"", self.kind, self.id);
        if let Some((key, values)) = &self.claim {
            let list: Vec<String> = values.iter().map(|v| format!("{v:?}")).collect();
            out.push_str(&format!(", {key} = [{}]", list.join(", ")));
        }
        out.push_str(" }");
        out
    }

    fn json(&self) -> Value {
        let mut v = json!({"kind": self.kind, "id": self.id});
        if let Some((key, values)) = &self.claim {
            v[*key] = json!(values);
        }
        v
    }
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

/// The category file the plugin ships.
fn category() -> String {
    let citation = json!({"source": "s"});
    json!({
        "schema_version": 3, "id": "c", "title": "T", "description": "D",
        "rules": [
            {"id": "gated", "name": "Gated", "message": "Found {match} in a sentinel.",
             "severity": "warning", "match": {"kind": "tokens", "tokens": [WORD]},
             "contexts": {"only": ["acme-sentinel"]}, "citation": citation},
            {"id": "free", "name": "Free", "message": "Found {match}.",
             "severity": "warning", "match": {"kind": "tokens", "tokens": [FREE]},
             "citation": citation},
            {"id": "swap", "name": "Swap", "message": "Use {replacement}.",
             "severity": "warning",
             "match": {"kind": "substitution", "substitutions": {SWAP: "gronkfixed"}},
             "citation": citation},
        ],
    })
    .to_string()
}

/// A project with the `acme` plugin, locked by its tree hash, and per-user directories.
pub struct World {
    dir: tempfile::TempDir,
    /// The config that the plugin commands run under (see [`World::with_plain_config`]).
    plain: String,
    /// Variables set for every `slopvac` run, after the per-user directories.
    parent_env: Vec<(String, String)>,
}

/// What a lint run returned.
pub struct Run {
    pub code: Option<i32>,
    /// The parsed standard output; `Null` when it holds no JSON.
    pub report: Value,
    pub stderr: String,
}

impl World {
    /// A world whose plugin declares `hooks` and whose config is `config`.
    pub fn new(hooks: &[Hook], config: &str) -> Self {
        Self::with_files(hooks, config, &[], "")
    }

    /// As [`World::new`], with a plugin whose manifest declares `network = true`.
    pub fn networked(hooks: &[Hook], config: &str) -> Self {
        let world = Self::new(hooks, config);
        let plugin = world.project().join("plugins/acme");
        let manifest = plugin.join("slopvac-plugin.toml");
        let text = fs::read_to_string(&manifest).unwrap();
        fs::write(&manifest, text.replace("network = false", "network = true")).unwrap();
        let digest = slopvac_plugins::extract::tree_hash_as(
            &plugin,
            slopvac_plugins::extract::ExecSource::Modes,
        )
        .unwrap();
        world.write(".slopvac/plugins.lock", lock_text(&digest));
        world
    }

    /// As [`World::new`], with more plugin files and `provides` lines.
    pub fn with_files(
        hooks: &[Hook],
        config: &str,
        files: &[(&str, &str)],
        provides: &str,
    ) -> Self {
        Self::with_plugin_lines(hooks, config, files, provides, "")
    }

    /// As [`World::with_files`], with `plugin` as more lines of the manifest's `[plugin]`
    /// table, such as an `env` list.
    pub fn with_plugin_lines(
        hooks: &[Hook],
        config: &str,
        files: &[(&str, &str)],
        provides: &str,
        plugin_lines: &str,
    ) -> Self {
        use std::os::unix::fs::PermissionsExt;
        let world = Self {
            dir: tempfile::tempdir().expect("tempdir"),
            plain: self::config("", ""),
            parent_env: Vec::new(),
        };
        let project = world.project();
        let plugin = project.join("plugins/acme");
        fs::create_dir_all(plugin.join("bin")).unwrap();
        fs::create_dir_all(plugin.join("categories")).unwrap();
        fs::create_dir_all(project.join(".slopvac")).unwrap();
        fs::create_dir_all(world.logs()).unwrap();
        fs::write(project.join("slopvac.toml"), config).unwrap();
        fs::write(plugin.join("categories/c.json"), category()).unwrap();
        for (name, text) in files {
            let path = plugin.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        let list: Vec<String> = hooks.iter().map(Hook::toml).collect();
        let manifest = format!(
            "schema_version = 3\nid = \"acme\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             kind = \"code\"\n[provides]\ncategories = [\"categories/c.json\"]\n{provides}\n\
             [plugin]\ncommand = \"bin/acme\"\nargs = ['{}']\nnetwork = false\n\
             hooks = [{}]\nfeatures = {{ required = [], optional = [] }}\n{plugin_lines}",
            world.logs().display(),
            list.join(", ")
        );
        fs::write(plugin.join("slopvac-plugin.toml"), manifest).unwrap();
        let decls: Vec<Value> = hooks.iter().map(Hook::json).collect();
        fs::write(world.logs().join("hooks.json"), json!(decls).to_string()).unwrap();
        let script = plugin.join("bin/acme");
        fs::write(&script, format!("#!{}\n{PLUGIN}", python().display())).unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(plugin.join(".slopvac-exec"), "bin/acme\n").unwrap();
        let digest = slopvac_plugins::extract::tree_hash_as(
            &plugin,
            slopvac_plugins::extract::ExecSource::Modes,
        )
        .unwrap();
        fs::write(project.join(".slopvac/plugins.lock"), lock_text(&digest)).unwrap();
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

    /// The installed binary, run in the project with per-user directories of the world's own.
    pub fn slopvac(&self) -> Command {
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
            // Set, it escapes every stderr line a second time, for the job log (TM-13).
            "GITHUB_ACTIONS",
            "FORCE_COLOR",
            "CLICOLOR_FORCE",
        ] {
            cmd.env_remove(var);
        }
        // A variable the test sets on purpose wins over the list above.
        for (k, v) in &self.parent_env {
            cmd.env(k, v);
        }
        cmd
    }

    /// Run the plugin commands under `plain` in place of a config that only lists the plugin,
    /// so the `[[plugins]]` entry they trust can carry an `env` list.
    #[must_use]
    pub fn with_plain(mut self, plain: &str) -> Self {
        plain.clone_into(&mut self.plain);
        self
    }

    /// Set `vars` in the environment of every `slopvac` run.
    #[must_use]
    pub fn with_parent_env(mut self, vars: &[(&str, &str)]) -> Self {
        self.parent_env = vars
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        self
    }

    /// Run `slopvac` with `args` under the plain config, as [`World::trust`] does, and return
    /// what it printed.
    pub fn plugins_step(&self, args: &[&str]) -> Output {
        let mut out = None;
        self.with_plain_config(|| {
            out = Some(self.slopvac().args(args).output_fenced().expect("run"));
        });
        out.unwrap()
    }

    /// The environment the plugin process last started with, or `None` when it never started.
    pub fn plugin_environ(&self) -> Option<std::collections::BTreeMap<String, String>> {
        let text = fs::read_to_string(self.logs().join("environ.json")).ok()?;
        Some(serde_json::from_str(&text).unwrap())
    }

    /// The environment of each start of the plugin process, sorted, so a run that starts it
    /// once per config shows every start whatever their order.
    pub fn plugin_environs(&self) -> Vec<std::collections::BTreeMap<String, String>> {
        let mut all: Vec<std::collections::BTreeMap<String, String>> =
            fs::read_to_string(self.logs().join("environs.jsonl"))
                .unwrap_or_default()
                .lines()
                .map(|l| serde_json::from_str(l).unwrap())
                .collect();
        all.sort();
        all
    }

    /// Sync the plugin in place. A refusal here means the manifest hook claims (`tags`,
    /// `suffixes`) are not accepted yet, which is the S1 feature these tests build on.
    pub fn sync(&self) {
        self.with_plain_config(|| self.step(&["--offline", "plugins", "sync"]));
    }

    /// Run `f` with a config that only lists the plugin, so the plugin commands do not depend
    /// on the `[hooks]` table, then restore the project config.
    fn with_plain_config(&self, f: impl FnOnce()) {
        let path = self.project().join("slopvac.toml");
        let real = fs::read_to_string(&path).unwrap();
        fs::write(&path, &self.plain).unwrap();
        f();
        fs::write(&path, real).unwrap();
    }

    /// Sync the plugin and record the user's trust in it.
    pub fn trust(&self) {
        self.sync();
        self.with_plain_config(|| self.step(&["--offline", "plugins", "trust", "acme"]));
    }

    /// A child project at `dir`, which does not extend the root config: its own copy of the
    /// plugin, locked and trusted there, and the config `config("", tail)`.
    pub fn child(&self, dir: &str, tail: &str) {
        let child = self.project().join(dir);
        copy_tree(
            &self.project().join("plugins/acme"),
            &child.join("plugins/acme"),
        );
        copy_tree(&self.project().join(".slopvac"), &child.join(".slopvac"));
        fs::write(child.join("slopvac.toml"), config("", "")).unwrap();
        self.step_in(dir, &["--offline", "plugins", "trust", "acme"]);
        fs::write(child.join("slopvac.toml"), config("", tail)).unwrap();
    }

    /// Like [`World::child`], with the plugin trusted under the nested config with `tail`
    /// itself, its directory the run root: a grant that `tail` lists is in the recorded trust,
    /// and the baseline launch of a run from above is not.
    pub fn child_trusted_as_root(&self, dir: &str, tail: &str) {
        let child = self.project().join(dir);
        copy_tree(
            &self.project().join("plugins/acme"),
            &child.join("plugins/acme"),
        );
        copy_tree(&self.project().join(".slopvac"), &child.join(".slopvac"));
        fs::write(child.join("slopvac.toml"), config("", tail)).unwrap();
        self.step_in(dir, &["--offline", "plugins", "trust", "acme"]);
    }

    /// Run the command `args` in the directory `dir` of the project, which must succeed.
    pub fn step_in(&self, dir: &str, args: &[&str]) {
        let out = self
            .slopvac()
            .current_dir(self.project().join(dir))
            .args(args)
            .output_fenced()
            .expect("run");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn step(&self, args: &[&str]) {
        let out = self.slopvac().args(args).output_fenced().expect("run");
        assert!(
            out.status.success(),
            "FEATURE MISSING: the fixture plugin did not load (`{}`): {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// How the plugin answers its next requests (see `fixtures/hooks/s2/plugin.py`).
    pub fn script(&self, script: &Value) {
        fs::write(self.logs().join("script.json"), script.to_string()).unwrap();
    }

    /// List `document-path` as an optional feature in the manifest, lock the changed tree, and
    /// make the plugin ask for it in its `initialize` reply. The plugin needs trust again.
    pub fn offer_document_path(&self) {
        let plugin = self.project().join("plugins/acme");
        let manifest = plugin.join("slopvac-plugin.toml");
        let text = fs::read_to_string(&manifest).unwrap();
        let offered = text.replace("optional = []", "optional = [\"document-path\"]");
        assert_ne!(offered, text, "the manifest lists its optional features");
        fs::write(&manifest, offered).unwrap();
        let digest = slopvac_plugins::extract::tree_hash_as(
            &plugin,
            slopvac_plugins::extract::ExecSource::Modes,
        )
        .unwrap();
        self.write(".slopvac/plugins.lock", lock_text(&digest));
        fs::write(self.logs().join("features.json"), r#"["document-path"]"#).unwrap();
    }

    /// Write `bytes` at `rel` in the project.
    pub fn write(&self, rel: &str, bytes: impl AsRef<[u8]>) {
        let path = self.project().join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    /// Replace the project config.
    pub fn write_config(&self, text: &str) {
        self.write("slopvac.toml", text);
    }

    /// How many times the plugin process started.
    pub fn spawns(&self) -> usize {
        fs::read_to_string(self.logs().join("spawns")).map_or(0, |s| s.lines().count())
    }

    /// The params of each request of `method` the plugin received, in order.
    pub fn requests(&self, method: &str) -> Vec<Value> {
        fs::read_to_string(self.logs().join("requests.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .filter(|v| v["method"] == method)
            .map(|v| v["params"].clone())
            .collect()
    }

    /// Every document of every request of `method`, in order.
    pub fn documents(&self, method: &str) -> Vec<Value> {
        self.requests(method)
            .iter()
            .flat_map(|p| p["documents"].as_array().unwrap().clone())
            .collect()
    }

    /// Run `slopvac lint --format json` with `args` after it.
    pub fn lint(&self, args: &[&str]) -> Run {
        self.run(&[&["lint", "--format", "json"][..], args].concat())
    }

    /// Run `slopvac` with `args`.
    pub fn run(&self, args: &[&str]) -> Run {
        Self::run_command(self.slopvac().args(args))
    }

    /// Run `slopvac lint --format json` with `args` after it, in the directory `dir` of the
    /// project.
    pub fn lint_in(&self, dir: &str, args: &[&str]) -> Run {
        let args = [&["lint", "--format", "json"][..], args].concat();
        Self::run_command(
            self.slopvac()
                .current_dir(self.project().join(dir))
                .args(args),
        )
    }

    /// As [`World::lint`], with `threads` worker threads.
    pub fn lint_threads(&self, threads: usize, args: &[&str]) -> Run {
        let args = [&["lint", "--format", "json"][..], args].concat();
        Self::run_command(
            self.slopvac()
                .env("RAYON_NUM_THREADS", threads.to_string())
                .args(args),
        )
    }

    /// Run `cmd`, and refuse a report that shows the `[hooks]` table unread.
    fn run_command(cmd: &mut Command) -> Run {
        let out = cmd.output_fenced().expect("run");
        let run = Run::of(&out);
        let unknown = run.report["notices"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|n| {
                n["code"] == "config-unknown-key"
                    && n["message"].as_str().is_some_and(|m| m.contains("`hooks`"))
            });
        assert!(
            !unknown,
            "FEATURE MISSING: the `[hooks]` table is not read yet: {}",
            run.report
        );
        run
    }

    /// The `acme:<tag>` requests and nothing else: the plugin received no request at all.
    pub fn assert_no_requests(&self) {
        assert!(
            self.requests("tagger/tag").is_empty()
                && self.requests("extractor/extract").is_empty()
                && self.requests("scorer/score").is_empty(),
            "the plugin received a request"
        );
    }
}

impl Run {
    /// The run of `out`.
    pub fn of(out: &Output) -> Self {
        Self {
            code: out.status.code(),
            report: serde_json::from_slice(&out.stdout).unwrap_or(Value::Null),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    }

    /// The report document at `path`.
    pub fn doc(&self, path: &str) -> &Value {
        self.report["documents"]
            .as_array()
            .and_then(|docs| docs.iter().find(|d| d["path"] == path))
            .unwrap_or_else(|| panic!("no document {path}: {}\n{}", self.report, self.stderr))
    }

    /// The findings of the document at `path` whose matched text is `word`.
    pub fn matched(&self, path: &str, word: &str) -> Vec<&Value> {
        self.doc(path)["findings"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f["matched_text"] == word)
            .collect()
    }

    /// Each notice about the document at `path`: its `unchecked` entries, and the run's notices.
    pub fn notices(&self, path: &str) -> Vec<&Value> {
        let mut all: Vec<&Value> = self.doc(path)["unchecked"]
            .as_array()
            .unwrap()
            .iter()
            .collect();
        if let Some(run) = self.report["notices"].as_array() {
            all.extend(run);
        }
        all
    }

    /// The codes of [`Run::notices`].
    pub fn codes(&self, path: &str) -> Vec<String> {
        self.notices(path)
            .iter()
            .filter_map(|n| n["code"].as_str().map(str::to_owned))
            .collect()
    }

    /// The codes in the document's own `unchecked` list.
    pub fn unchecked(&self, path: &str) -> Vec<String> {
        self.doc(path)["unchecked"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|n| n["code"].as_str().map(str::to_owned))
            .collect()
    }

    /// The run reports `code`: as a notice of the document at `path`, or as `error[<code>]:` on
    /// standard error.
    pub fn reported(&self, path: &str, code: &str) -> bool {
        // A document that the engine skipped (a budget breach) has no entry in the report.
        let listed = self.report["documents"]
            .as_array()
            .is_some_and(|docs| docs.iter().any(|d| d["path"] == path));
        (listed && self.codes(path).iter().any(|c| c == code))
            || self
                .stderr
                .lines()
                .any(|l| l.starts_with(&format!("error[{code}]: ")))
    }

    /// The run exited 2 with `error[<code>]:` as a line of standard error, and linted no
    /// document.
    pub fn assert_refused(&self, code: &str) {
        assert_eq!(self.code, Some(2), "{}\n{}", self.report, self.stderr);
        assert!(
            self.stderr
                .lines()
                .any(|l| l.starts_with(&format!("error[{code}]: "))),
            "want error[{code}]:\n{}",
            self.stderr
        );
        let docs = self.report["documents"].as_array().map_or(0, Vec::len);
        assert_eq!(docs, 0, "a document was linted: {}", self.report);
    }
}

/// The project config that lists the plugin, with top-level keys `head` before it and the
/// tables `tail` after it.
pub fn config(head: &str, tail: &str) -> String {
    format!(
        "schema_version = 3\n{head}\n[[plugins]]\nid = \"acme\"\nsource = \"plugins/acme\"\n\n{tail}\n"
    )
}

/// The byte range of the first `needle` in `text`.
pub fn span_of(text: &str, needle: &str) -> (usize, usize) {
    let start = text
        .find(needle)
        .unwrap_or_else(|| panic!("no {needle:?} in {text:?}"));
    (start, start + needle.len())
}

/// Copy the tree at `from` to `to`, with each file's permissions.
fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// The lock that pins the plugin at `plugins/acme` to the tree hash `digest`.
fn lock_text(digest: &impl std::fmt::Display) -> String {
    format!(
        "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nkind = \"code\"\n\
         version = \"1.0.0\"\nslopvac_api = 1\nsource = \"plugins/acme\"\n\
         digest = \"{digest}\"\n"
    )
}
