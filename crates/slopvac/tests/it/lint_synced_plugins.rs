//! `slopvac lint` with the plugins the project config lists, through the installed binary. Each
//! plugin is synced into the plugin store first, as a user would, and the lint run then loads it
//! from the lock and the store (config.md, section 1.3.1; plugins.md, section 2).
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use slopvac_fs::fork_fence::FencedCommand as _;
use std::fmt::Write as _;
use std::fs;
use std::io::Write as _;
use std::path::PathBuf;

use assert_cmd::Command;
use rstest::rstest;
use serde_json::{Value, json};

use crate::binary_run;
// The guard that deletes the sealed trees the plugin store installs (testing-rust.md,
// Temporary directories).
#[path = "../../../slopvac-plugins/tests/it/support/mod.rs"]
mod scratch;
use crate::support;
use support::archive::targz;

/// A word no core rule matches, so a finding on it comes from the plugin.
const WORD: &str = "zorbleflux";

/// A category file with one rule that matches [`WORD`].
fn category() -> String {
    format!(
        r#"{{"schema_version":3,"id":"c","title":"T","description":"D","rules":[{{"id":"hit","name":"N","message":"Found {{match}}.","severity":"warning","match":{{"kind":"tokens","tokens":["{WORD}"]}},"citation":{{"source":"s"}}}}]}}"#
    )
}

/// The `SLOPVAC_TRUST` hash of the data plugin `plugin` of the project at `project`: the portable
/// hash of its id and path text for a directory read in place, and the hash of the lock's digest
/// for any other source (policies.md, section 1.6).
fn env_hash(project: &std::path::Path, plugin: &slopvac_plugins::lock::LockedPlugin) -> String {
    let tree = match plugin.source.kind() {
        slopvac_plugins::lock::SourceKind::Path(rel) if project.join(rel).is_dir() => {
            slopvac_plugins::lock::Digest::of_path_source(rel).to_string()
        }
        _ => plugin.digest.to_string(),
    };
    slopvac_plugins::trust::data_trust_hash(plugin.id.as_str(), &tree).to_string()
}

/// A data plugin for [`Sandbox::install_data`]: its id, its `provides` table and its files.
type DataPlugin<'a> = (&'a str, &'a str, &'a [(&'a str, String)]);

/// Append formatted text to `out`.
#[expect(
    clippy::let_underscore_must_use,
    reason = "writing to a `String` cannot fail"
)]
fn push_fmt(out: &mut String, args: std::fmt::Arguments<'_>) {
    let _ = out.write_fmt(args);
}

/// A project directory and per-user directories that belong to one test.
struct Sandbox {
    dir: scratch::Scratch,
}

impl Sandbox {
    fn new() -> Self {
        let dir = scratch::scratch();
        fs::create_dir_all(dir.path().join("project/.slopvac")).unwrap();
        fs::create_dir_all(dir.path().join("project/dist")).unwrap();
        Self { dir }
    }

    fn project(&self) -> PathBuf {
        self.dir.path().join("project")
    }

    fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    fn slopvac(&self) -> Command {
        self.slopvac_with_data(&self.home().join("data"))
    }

    /// As [`Sandbox::slopvac`], with `data` as the data directory, which holds the plugin store.
    fn slopvac_with_data(&self, data: &std::path::Path) -> Command {
        let home = self.home();
        let mut cmd = Command::cargo_bin("slopvac").expect("binary builds");
        cmd.current_dir(self.project())
            .env("SLOPVAC_NO_UPDATE_CHECK", "1")
            .env("HOME", &home)
            .env("XDG_CACHE_HOME", home.join("cache"))
            .env("XDG_CONFIG_HOME", home.join("config"))
            .env("XDG_DATA_HOME", data)
            .env("XDG_STATE_HOME", home.join("state"))
            .env("NO_COLOR", "1");
        for var in [
            "SLOPVAC_OFFLINE",
            "SLOPVAC_LOG",
            "SLOPVAC_CACHE_DIR",
            "SLOPVAC_TRUST",
            "CI",
            "FORCE_COLOR",
            "CLICOLOR_FORCE",
        ] {
            cmd.env_remove(var);
        }
        cmd
    }

    /// Put plugin `acme` 1.0.0 of `kind` with `files` in the project as `dist/acme.tar.gz`, list
    /// it in the config and the lock, sync it into the store, and write `doc.md`, which holds
    /// [`WORD`]. A code plugin declares no hooks.
    fn install(&self, kind: &str, provides: &str, files: &[(&str, String)]) {
        self.install_with(kind, "1.0.0", provides, "[]", files);
    }

    /// As [`Sandbox::install`], at `version`, and for a code plugin with the hooks `hooks`.
    fn install_with(
        &self,
        kind: &str,
        version: &str,
        provides: &str,
        hooks: &str,
        files: &[(&str, String)],
    ) {
        let digest = self.archive("acme", kind, version, provides, hooks, files);
        self.lock_and_sync(&[("acme", kind, version, digest)]);
    }

    /// Put data plugins, each `(id, provides, files)` at 1.0.0, in the project as
    /// `dist/<id>.tar.gz`, list them in that order in the config and the lock, sync them, and
    /// write `doc.md`, which holds [`WORD`].
    fn install_data(&self, plugins: &[DataPlugin<'_>]) {
        let entries: Vec<_> = plugins
            .iter()
            .map(|(id, provides, files)| {
                let digest = self.archive(id, "data", "1.0.0", provides, "[]", files);
                (*id, "data", "1.0.0", digest)
            })
            .collect();
        self.lock_and_sync(&entries);
    }

    /// Write plugin `id` with `files` as `dist/<id>.tar.gz` and return the archive's digest.
    /// A file's content is any bytes, so a test can ship one that is not UTF-8.
    fn archive<T: AsRef<[u8]>>(
        &self,
        id: &str,
        kind: &str,
        version: &str,
        provides: &str,
        hooks: &str,
        files: &[(&str, T)],
    ) -> String {
        let plugin = if kind == "code" {
            format!(
                "\n[plugin]\ncommand = \"bin/{id}\"\nnetwork = false\nhooks = {hooks}\n\
                 features = {{ required = [], optional = [] }}\n"
            )
        } else {
            String::new()
        };
        let manifest = format!(
            "schema_version = 3\nid = \"{id}\"\nversion = \"{version}\"\nslopvac_api = 1\n\
             kind = \"{kind}\"\n\n[provides]\n{provides}\n{plugin}"
        );
        let mut all: Vec<(&str, &[u8])> = vec![("slopvac-plugin.toml", manifest.as_bytes())];
        all.extend(files.iter().map(|(name, data)| (*name, data.as_ref())));
        let archive = targz(&all);
        fs::write(self.project().join(format!("dist/{id}.tar.gz")), &archive).unwrap();
        slopvac_plugins::oci::Digest::of(&archive).to_string()
    }

    /// List each `(id, kind, version, digest)` archive plugin in that order in the config and
    /// the lock, sync them into the store, and write `doc.md`, which holds [`WORD`].
    fn lock_and_sync(&self, entries: &[(&str, &str, &str, String)]) {
        let mut config = String::from("schema_version = 3\n");
        let mut lock = String::from("schema_version = 3\n");
        for (id, kind, version, digest) in entries {
            push_fmt(
                &mut config,
                format_args!("\n[[plugins]]\nid = \"{id}\"\nsource = \"dist/{id}.tar.gz\"\n"),
            );
            push_fmt(
                &mut lock,
                format_args!(
                    "\n[[plugins]]\nid = \"{id}\"\nkind = \"{kind}\"\n\
                     version = \"{version}\"\nslopvac_api = 1\nsource = \"dist/{id}.tar.gz\"\n\
                     digest = \"{digest}\"\n"
                ),
            );
        }
        fs::write(self.project().join("slopvac.toml"), config).unwrap();
        fs::write(self.project().join(".slopvac/plugins.lock"), lock).unwrap();
        self.slopvac()
            .args(["--offline", "plugins", "sync"])
            .assert()
            .success();
        // A data plugin's content changes lint results, so the user trusts it, as for code.
        for (id, kind, ..) in entries {
            if *kind == "data" {
                self.trust(id);
            }
        }
        fs::write(
            self.project().join("doc.md"),
            format!("# Title\n\nA {WORD} here.\n"),
        )
        .unwrap();
    }

    /// `slopvac plugins trust <id>` for each data plugin that the project's lock pins, as a user
    /// trusts each data plugin they list or require.
    fn trust_data(&self) {
        let lock = slopvac_plugins::lock::read_project_lock(&self.project(), false).unwrap();
        for plugin in lock.plugins() {
            if plugin.kind == slopvac_plugins::lock::PluginKind::Data {
                self.trust(plugin.id.as_str());
            }
        }
    }

    /// The `SLOPVAC_TRUST` value that names the content hash of each data plugin the project's
    /// lock pins, as CI trusts them without a `plugins trust` run; `None` when it pins none.
    fn data_trust_env(&self) -> Option<String> {
        let lock = slopvac_plugins::lock::read_project_lock(&self.project(), false).unwrap();
        let hashes: Vec<String> = lock
            .plugins()
            .iter()
            .filter(|p| p.kind == slopvac_plugins::lock::PluginKind::Data)
            .map(|p| env_hash(&self.project(), p))
            .collect();
        (!hashes.is_empty()).then(|| hashes.join(","))
    }

    /// `slopvac plugins trust <id>`, which must succeed.
    fn trust(&self, id: &str) {
        self.slopvac()
            .args(["--offline", "plugins", "trust", id])
            .assert()
            .success();
    }

    /// Put data plugin `acme` with `files` in the project as the directory `plugins/acme`, lock
    /// it by its path, list it in the config, sync it (which uses it in place), and write
    /// `doc.md`, which holds [`WORD`].
    fn install_dir(&self, files: &[(&str, String)]) {
        self.install_dir_with("categories = [\"categories/c.json\"]", files);
    }

    /// As [`Sandbox::install_dir`], with `provides` as the manifest's `[provides]` table.
    fn install_dir_with(&self, provides: &str, files: &[(&str, String)]) {
        let dir = self.project().join("plugins/acme");
        let manifest = format!(
            "schema_version = 3\nid = \"acme\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             kind = \"data\"\n\n[provides]\n{provides}\n"
        );
        for (name, text) in std::iter::once(&("slopvac-plugin.toml", manifest)).chain(files) {
            let path = dir.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        fs::write(
            self.project().join("slopvac.toml"),
            "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nsource = \"plugins/acme\"\n",
        )
        .unwrap();
        fs::write(
            self.project().join(".slopvac/plugins.lock"),
            "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nkind = \"data\"\n\
             version = \"1.0.0\"\nslopvac_api = 1\nsource = \"plugins/acme\"\n",
        )
        .unwrap();
        self.slopvac()
            .args(["--offline", "plugins", "sync"])
            .assert()
            .success();
        self.trust("acme");
        fs::write(
            self.project().join("doc.md"),
            format!("# Title\n\nA {WORD} here.\n"),
        )
        .unwrap();
    }

    /// `slopvac <args>`: the exit code, stdout and stderr.
    fn run(&self, args: &[&str]) -> (Option<i32>, String, String) {
        let out = self.slopvac().args(args).output().expect("run");
        (
            out.status.code(),
            String::from_utf8(out.stdout).unwrap(),
            String::from_utf8(out.stderr).unwrap(),
        )
    }

    /// The content hash that `plugins trust acme` records for the installed plugin, with the
    /// record removed again, so the plugin is untrusted and only the hash remains.
    fn trust_hash_of_acme(&self) -> String {
        let out = self
            .slopvac()
            .args(["--offline", "plugins", "trust", "acme"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        let text = String::from_utf8(out).unwrap();
        let hash = text
            .split_whitespace()
            .find(|w| w.starts_with("sha256:"))
            .expect("`plugins trust` prints the content hash")
            .to_owned();
        self.slopvac()
            .args(["--offline", "plugins", "untrust", "acme"])
            .assert()
            .success();
        hash
    }

    /// Add a symbolic link to the installed tree of `acme` in the plugin store, which no walk of
    /// a plugin tree accepts. A command that reads the installed tree then fails with a code of
    /// its own, whatever else it checks.
    fn break_the_installed_tree(&self) {
        fn find(dir: &std::path::Path) -> Option<PathBuf> {
            for entry in fs::read_dir(dir).ok()? {
                let path = entry.ok()?.path();
                if path.is_dir() {
                    if let Some(found) = find(&path) {
                        return Some(found);
                    }
                } else if path.file_name().is_some_and(|n| n == "slopvac-plugin.toml") {
                    return path.parent().map(PathBuf::from);
                }
            }
            None
        }
        let tree = find(&self.dir.path().join("home/data")).expect("an installed tree");
        fs::set_permissions(&tree, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        std::os::unix::fs::symlink("slopvac-plugin.toml", tree.join("link")).unwrap();
    }

    /// `slopvac lint --format json doc.md`: the exit code, the report and stderr.
    fn lint(&self) -> (Option<i32>, Value, String) {
        self.lint_with_data(&self.home().join("data"))
    }

    /// As [`Sandbox::lint`], with `data` as the data directory.
    fn lint_with_data(&self, data: &std::path::Path) -> (Option<i32>, Value, String) {
        Self::lint_output(self.slopvac_with_data(data))
    }

    /// [`Self::lint`] with `SLOPVAC_TRUST` set to `trust`, when given.
    fn lint_with_trust(&self, trust: Option<&str>) -> (Option<i32>, Value, String) {
        let mut cmd = self.slopvac();
        if let Some(trust) = trust {
            cmd.env("SLOPVAC_TRUST", trust);
        }
        Self::lint_output(cmd)
    }

    /// [`Self::lint`] with the options `extra` after `doc.md`.
    fn lint_with_args(&self, extra: &[&str]) -> (Option<i32>, Value, String) {
        Self::lint_output_with(self.slopvac(), extra)
    }

    /// Run `cmd` as `lint --format json doc.md`: the exit code, the report and stderr.
    fn lint_output(cmd: Command) -> (Option<i32>, Value, String) {
        Self::lint_output_with(cmd, &[])
    }

    /// [`Self::lint_output`] with the options `extra` after `doc.md`.
    fn lint_output_with(mut cmd: Command, extra: &[&str]) -> (Option<i32>, Value, String) {
        let out = cmd
            .args(["lint", "--format", "json", "doc.md"])
            .args(extra)
            .output()
            .expect("run");
        let report = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
        (
            out.status.code(),
            report,
            String::from_utf8(out.stderr).unwrap(),
        )
    }
}

/// The first word of `out` that is an absolute path: a word that starts with `/` at the start
/// of a line or after a space, once leading quotes and brackets are trimmed.
fn first_absolute_word(out: &str) -> Option<&str> {
    out.lines()
        .flat_map(|line| line.split(' '))
        .map(|word| word.trim_start_matches(['`', '\'', '"', '(']))
        .find(|word| word.starts_with('/'))
}

/// Assert that `out` names no absolute path (policies.md, section 1.7): neither the plugin
/// store, nor the test's temporary directory (which holds the project), nor any word that
/// starts with `/`. Paths under the project root are shown relative to it, so they get no
/// exemption.
fn assert_no_absolute_path(sandbox: &Sandbox, out: &str) {
    let store = sandbox.home().join("data/slopvac");
    let temp = sandbox.dir.path().to_path_buf();
    for root in [store, temp] {
        let canonical = fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
        for path in [root, canonical] {
            let text = path.to_str().unwrap();
            assert!(!out.contains(text), "names {text}: {out}");
        }
    }
    if let Some(word) = first_absolute_word(out) {
        panic!("names the absolute path {word}: {out}");
    }
}

#[test]
fn absolute_word_finder_flags_project_root_paths() {
    let sandbox = Sandbox::new();
    let project = sandbox.project();
    let out = format!("error: `{}/doc.md` is bad", project.display());
    assert_eq!(
        first_absolute_word(&out),
        Some(format!("{}/doc.md`", project.display()).as_str())
    );
    assert_eq!(first_absolute_word("doc.md:1:2 warning (a/b)"), None);
}

/// A category file `id` with one rule `rule` that matches [`WORD`].
fn category_with(id: &str, rule: &str) -> String {
    format!(
        r#"{{"schema_version":3,"id":"{id}","title":"T","description":"D","rules":[{{"id":"{rule}","name":"N","message":"Found {{match}}.","severity":"warning","match":{{"kind":"tokens","tokens":["{WORD}"]}},"citation":{{"source":"s"}}}}]}}"#
    )
}

/// The rule id of every finding in `report`.
fn rule_ids(report: &Value) -> Vec<String> {
    report["documents"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|d| d["findings"].as_array().into_iter().flatten())
        .filter_map(|f| f["rule_id"].as_str().map(str::to_owned))
        .collect()
}

/// A listed data plugin's rule takes part in the run: its finding carries the qualified id
/// `<plugin>:<category>.<rule>` (plugins.md, section 2).
#[test]
fn heavy_a_synced_data_plugin_rule_reports_its_finding() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "data",
        "categories = [\"categories/c.json\"]",
        &[("categories/c.json", category())],
    );

    let (_, report, stderr) = sandbox.lint();

    assert!(
        rule_ids(&report).iter().any(|id| id == "acme:c.hit"),
        "no acme:c.hit finding: {report}\n{stderr}"
    );
}

/// A nested config that extends the config of its repository inherits its `plugins`, and the
/// lock that pins them sits beside the file that lists them (config.md, section 1.3.5).
#[test]
fn heavy_a_nested_config_that_extends_the_root_uses_the_root_plugins_and_lock() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "data",
        "categories = [\"categories/c.json\"]",
        &[("categories/c.json", category())],
    );
    let nested = sandbox.project().join("pkg");
    fs::create_dir_all(&nested).unwrap();
    fs::write(
        nested.join("slopvac.toml"),
        "schema_version = 3\nextends = [\"../slopvac.toml\"]\n",
    )
    .unwrap();
    fs::write(
        nested.join("doc.md"),
        format!("# Title\n\nA {WORD} here.\n"),
    )
    .unwrap();

    let out = sandbox
        .slopvac()
        .args(["lint", "--format", "json", "pkg/doc.md"])
        .output()
        .expect("run");
    let report: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    assert!(
        rule_ids(&report).iter().any(|id| id == "acme:c.hit"),
        "no acme:c.hit finding: {report}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let sync = sandbox
        .slopvac()
        .current_dir(&nested)
        .args(["--offline", "plugins", "sync"])
        .output()
        .expect("run");
    assert_eq!(
        sync.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&sync.stderr)
    );
    // The sync went through the entries of the root lock: the nested directory has none.
    let stdout = String::from_utf8_lossy(&sync.stdout);
    let entries: Vec<&str> = stdout
        .lines()
        .filter(|l| !l.starts_with("notice["))
        .collect();
    assert_eq!(entries, ["acme 1.0.0: unchanged"], "{stdout}");
    assert!(
        !nested.join(".slopvac").exists(),
        "the nested directory holds no lock or state"
    );

    // `plugins add` in the nested directory would edit the list of the root config, which the
    // nested config only extends, so it is refused.
    let add = sandbox
        .slopvac()
        .current_dir(&nested)
        .args([
            "--offline",
            "plugins",
            "add",
            "beta",
            "--source",
            "dist/beta.tar.gz",
        ])
        .output()
        .expect("run");
    assert_eq!(add.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&add.stderr).contains("plugins-add-inherited"),
        "{}",
        String::from_utf8_lossy(&add.stderr)
    );

    assert!(!nested.join(".slopvac").exists());
}

/// A nested config that takes its `plugins` list from a fragment beside the root config, and
/// not from the root config, does not use the root lock: the root lock pins the list of the
/// root config only (config.md, section 1.3.5). A plugin that the root lock still pins but the
/// root config no longer lists stays unloaded, and `plugins sync` in the nested directory
/// does not read or rewrite the root lock.
#[test]
fn heavy_a_nested_config_that_extends_a_fragment_beside_the_root_does_not_use_the_root_lock() {
    let sandbox = Sandbox::new();
    let files = [("categories/c.json", category())];
    sandbox.install_data(&[
        ("acme", "categories = [\"categories/c.json\"]", &files),
        ("beta", "categories = [\"categories/c.json\"]", &files),
    ]);
    let project = sandbox.project();
    fs::write(project.join("slopvac.toml"), "schema_version = 3\n").unwrap();
    fs::write(
        project.join("fragment.toml"),
        "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nsource = \"dist/acme.tar.gz\"\n",
    )
    .unwrap();
    let nested = project.join("pkg");
    fs::create_dir_all(&nested).unwrap();
    fs::write(
        nested.join("slopvac.toml"),
        "schema_version = 3\nextends = [\"../fragment.toml\"]\n",
    )
    .unwrap();
    fs::write(
        nested.join("doc.md"),
        format!("# Title\n\nA {WORD} here.\n"),
    )
    .unwrap();
    let root_lock = project.join(".slopvac/plugins.lock");
    let before = fs::read(&root_lock).unwrap();

    let out = sandbox
        .slopvac()
        .args(["lint", "--format", "json", "pkg/doc.md"])
        .output()
        .expect("run");
    let report: Value = serde_json::from_slice(&out.stdout).expect("lint JSON");
    assert!(
        !rule_ids(&report).iter().any(|id| id.starts_with("acme:")),
        "the root lock loaded acme: {report}"
    );
    // The nested list names acme, which no lock of the nested directory pins, so the run
    // stops before it lints a document.
    assert_eq!(out.status.code(), Some(2), "{report}");
    assert_eq!(report["documents"], json!([]), "{report}");
    let notices: Vec<&str> = report["notices"]
        .as_array()
        .expect("notices")
        .iter()
        .map(|n| n["code"].as_str().unwrap())
        .collect();
    assert_eq!(notices, ["plugin-not-locked"], "{report}");

    // `plugins sync` in the nested directory reads the lock of the nested list, not the root
    // lock: there is none, so it syncs no plugin, writes no lock there, and leaves the root
    // lock as it was.
    let sync = sandbox
        .slopvac()
        .current_dir(&nested)
        .args(["--offline", "plugins", "sync", "--format", "json"])
        .output()
        .expect("run");
    let stdout = String::from_utf8(sync.stdout).unwrap();
    assert_eq!(
        sync.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&sync.stderr)
    );
    let doc = crate::plugins_output::document(&stdout);
    assert_eq!(doc["command"], "sync");
    assert_eq!(doc["result"], json!({ "plugins": [] }), "{stdout}");
    assert_eq!(
        crate::plugins_output::notice_codes(&doc),
        ["revocation-list-missing"]
    );
    assert!(
        !nested.join(".slopvac/plugins.lock").exists(),
        "the nested sync wrote a lock"
    );
    assert_eq!(
        fs::read(&root_lock).unwrap(),
        before,
        "the nested sync rewrote the root lock"
    );
}

/// A listed data plugin's `what` and `why` survive the installed-plugin load: `explain` shows
/// both, and the lint report carries `why` on the finding of the rule that states it and on
/// no other finding.
#[test]
fn nightly_a_synced_data_plugin_rule_carries_its_what_and_why() {
    let rule = |id: &str, reasons: &str| {
        format!(
            r#"{{"id":"{id}","name":"N","message":"Found {{match}}.",{reasons}"severity":"warning","match":{{"kind":"tokens","tokens":["{WORD}"]}},"citation":{{"source":"s"}}}}"#
        )
    };
    let category = format!(
        r#"{{"schema_version":3,"id":"c","title":"T","description":"D","rules":[{},{}]}}"#,
        rule("hit", r#""what":"Flags the word.","why":"The word pads.","#),
        rule("plain", "")
    );
    let sandbox = Sandbox::new();
    sandbox.install(
        "data",
        "categories = [\"categories/c.json\"]",
        &[("categories/c.json", category)],
    );

    let explain = |id: &str| -> Value {
        let (code, out, err) = sandbox.run(&["explain", id, "--format", "json"]);
        assert_eq!(code, Some(0), "{err}");
        serde_json::from_str(&out).expect("explain JSON")
    };
    let hit = explain("acme:c.hit");
    assert_eq!(
        (&hit["what"], &hit["why"]),
        (&json!("Flags the word."), &json!("The word pads."))
    );
    let plain = explain("acme:c.plain");
    assert_eq!(
        (plain.get("what"), plain.get("why")),
        (None, None),
        "{plain}"
    );

    let (_, report, stderr) = sandbox.lint();
    let mut whys: Vec<(String, Option<Value>)> = report["documents"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|d| d["findings"].as_array().into_iter().flatten())
        .filter_map(|f| {
            let id = f["rule_id"].as_str()?.strip_prefix("acme:")?.to_owned();
            Some((id, f.get("why").cloned()))
        })
        .collect();
    whys.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        whys,
        [
            ("c.hit".to_owned(), Some(json!("The word pads."))),
            ("c.plain".to_owned(), None)
        ],
        "{report}\n{stderr}"
    );
}

/// The document score of `doc.md` in a project with plugin `acme`, whose category `c` carries
/// weight 1000 in its own rule data and whose one rule, `acme:c.hit`, the config turns off.
/// `tail` ends the config. The document has 70 words, so the score goes by density:
/// `prose-craft` scores 0 under its tiny budget and weighs as much as `orwell`, and the high
/// document budget leaves the weighted category score to decide the document score (as in
/// `lint_category_weights`). A category at 100 with weight 1000 lifts that score to about 100.
fn score_with_the_plugin_rule_off(tail: &str) -> f64 {
    plugin_category_score("[rules]\n\"acme:c.hit\" = \"off\"\n", tail, &[])
}

/// As [`score_with_the_plugin_rule_off`], with `rules` as the config's `[rules]` table and the
/// lint options `args`, which together must turn `acme:c.hit` off.
fn plugin_category_score(rules: &str, tail: &str, args: &[&str]) -> f64 {
    let heavy = format!(
        r#"{{"schema_version":3,"id":"c","title":"T","description":"D","weight":1000.0,"rules":[{{"id":"hit","name":"N","message":"Found {{match}}.","severity":"warning","match":{{"kind":"tokens","tokens":["{WORD}"]}},"citation":{{"source":"s"}}}}]}}"#
    );
    let sandbox = Sandbox::new();
    sandbox.install(
        "data",
        "categories = [\"categories/c.json\"]",
        &[("categories/c.json", heavy)],
    );
    fs::write(
        sandbox.project().join("doc.md"),
        format!(
            "# Retries\n\nThe client utilizes exponential backoff prior to the third {WORD}.\n\n\
             The client sends one request to the server. The server reads the request and \
             returns a result. The client then sends the next request. When a request fails, \
             the client waits for ten seconds and sends it again. After three failures, the \
             client writes the error to the log and stops. This keeps the load on the server low.\n"
        ),
    )
    .unwrap();
    let config = fs::read_to_string(sandbox.project().join("slopvac.toml")).unwrap();
    fs::write(
        sandbox.project().join("slopvac.toml"),
        format!(
            "{config}\n[thresholds]\nmax_total_per_100_words = 1000\n\n\
             [categories.prose-craft]\nweight = 50.0\nmax_per_100_words = 0.01\n\n\
             [categories.orwell]\nweight = 50.0\n\n{rules}{tail}"
        ),
    )
    .unwrap();
    let (code, report, stderr) = sandbox.lint_with_args(args);
    assert!(
        matches!(code, Some(0 | 1)),
        "a complete run: {report}\n{stderr}"
    );
    let doc = &report["documents"][0];
    assert!(
        !rule_ids(&report).iter().any(|id| id == "acme:c.hit"),
        "the plugin rule is off: {doc}"
    );
    doc["score"].as_f64().expect("a score")
}

/// A plugin category whose every rule the config turns off is inactive, so the weight in its
/// rule data counts for nothing: the score equals that of a config that weighs it 0
/// (slopvac-gjb9, maintainer ruling).
#[test]
fn heavy_a_plugin_category_with_every_rule_off_weighs_nothing_in_the_score() {
    let inactive = score_with_the_plugin_rule_off("");
    let zero = score_with_the_plugin_rule_off("\n[categories.\"acme:c\"]\nweight = 0.0\n");
    assert!(
        zero < 90.0,
        "the weighted categories lower the score: {zero}"
    );
    assert!((inactive - zero).abs() < 1e-9, "{inactive} vs {zero}");
}

/// `--disable` on the last enabled rule of a category makes the category inactive, so the
/// weight in its rule data counts for nothing, as when the config turns that rule off
/// (config.md, section 4).
#[test]
fn heavy_disabling_the_last_enabled_rule_of_a_plugin_category_zeroes_its_weight() {
    let disable = ["--disable", "acme:c.hit"];
    let disabled = plugin_category_score("", "", &disable);
    let zero = plugin_category_score("", "\n[categories.\"acme:c\"]\nweight = 0.0\n", &disable);
    assert!(
        zero < 90.0,
        "the weighted categories lower the score: {zero}"
    );
    assert!((disabled - zero).abs() < 1e-9, "{disabled} vs {zero}");
}

/// A weight that the config sets explicitly wins over inactivity: the same inactive category
/// keeps it and lifts the score, as the `core:legacy-*` styles rely on for 2.x parity.
#[test]
fn heavy_an_explicit_weight_keeps_an_inactive_plugin_category_in_the_score() {
    let kept = score_with_the_plugin_rule_off("\n[categories.\"acme:c\"]\nweight = 1000.0\n");
    let zero = score_with_the_plugin_rule_off("\n[categories.\"acme:c\"]\nweight = 0.0\n");
    assert!(kept > zero + 10.0, "{kept} vs {zero}");
}

/// A rule gated on `acme-note`, a context tag that only the plugin's tagger emits, at [`WORD`].
fn gated_category() -> String {
    let rule = format!(
        r#"{{"id":"gated","name":"N","message":"Found {{match}}.","severity":"warning","match":{{"kind":"tokens","tokens":["{WORD}"]}},"contexts":{{"only":["acme-note"]}},"citation":{{"source":"s"}}}}"#
    );
    category_with_rules("c", &rule)
}

/// A synced plugin's tagger takes part in the run: its tag turns on the plugin rule that the
/// tag gates, and the run reports no plugin content that it does not apply. Without the tagger,
/// the gated rule stays silent.
#[rstest]
#[case::with_the_tagger(true)]
#[case::without_it(false)]
fn a_synced_tagger_tag_turns_on_the_plugin_rule_it_gates(#[case] with_tagger: bool) {
    let sandbox = Sandbox::new();
    let mut files = vec![("categories/c.json", gated_category())];
    let mut provides = "categories = [\"categories/c.json\"]".to_owned();
    if with_tagger {
        provides.push_str("\ntaggers = [\"taggers/t.yaml\"]");
        files.push((
            "taggers/t.yaml",
            format!(
                "schema_version: 3\nid: acme-t\ntag: acme-note\nmatch:\n  - pattern: '{WORD}'\n"
            ),
        ));
    }
    sandbox.install("data", &provides, &files);

    let (code, report, stderr) = sandbox.lint();

    assert_eq!(
        rule_ids(&report).iter().any(|id| id == "acme:c.gated"),
        with_tagger,
        "{report}\n{stderr}"
    );
    assert_eq!(not_applied(&report), Vec::<Value>::new(), "{report}");
    // Nothing of the plugin goes unapplied, so the run is complete.
    assert_ne!(code, Some(2), "{stderr}");
}

/// A code plugin that `plugins trust` has not trusted loads none of its data files: its rule
/// file adds no rule, and the run exits 2 with `plugin-untrusted` (config.md, section 1.3.1).
#[test]
fn an_untrusted_code_plugin_contributes_no_rule_and_lint_exits_2_with_plugin_untrusted() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "code",
        "categories = [\"categories/c.json\"]",
        &[
            ("categories/c.json", category()),
            ("bin/acme", String::new()),
        ],
    );

    let (code, report, stderr) = sandbox.lint();

    assert_eq!(code, Some(2), "{stderr}");
    assert!(stderr.starts_with("error[plugin-untrusted]: "), "{stderr}");
    assert!(
        !rule_ids(&report).iter().any(|id| id.starts_with("acme:")),
        "{report}"
    );
}

/// Once `plugins trust` records the installed code plugin, its rule file loads and its rule
/// reports, so the trust that a lint run reads is the trust that the command records.
#[test]
fn a_trusted_code_plugin_rule_reports_its_finding() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "code",
        "categories = [\"categories/c.json\"]",
        &[
            ("categories/c.json", category()),
            ("bin/acme", String::new()),
        ],
    );
    sandbox
        .slopvac()
        .args(["--offline", "plugins", "trust", "acme"])
        .assert()
        .success();

    let (_, report, stderr) = sandbox.lint();

    assert!(
        rule_ids(&report).iter().any(|id| id == "acme:c.hit"),
        "no acme:c.hit finding: {report}\n{stderr}"
    );
}

impl Sandbox {
    /// `slopvac doctor --format json`: the exit code, the report's `ok` and the `load` of the
    /// entry of `acme`.
    fn doctor_load_of_acme(&self) -> (Option<i32>, Value, Value) {
        let out = self
            .slopvac()
            .args(["doctor", "--format", "json"])
            .output()
            .expect("run");
        let doc: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
        let entry = doc["plugins"]["items"]
            .as_array()
            .and_then(|items| items.iter().find(|p| p["id"] == "acme"))
            .cloned();
        assert!(entry.is_some(), "no acme entry: {doc}");
        let entry = entry.unwrap_or_default();
        (out.status.code(), doc["ok"].clone(), entry["load"].clone())
    }
}

/// Doctor loads each installed plugin as a run would: a synced data plugin loads, and its entry
/// says so.
#[test]
fn doctor_reports_that_a_synced_data_plugin_loads() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "data",
        "categories = [\"categories/c.json\"]",
        &[("categories/c.json", category())],
    );

    let (code, ok, load) = sandbox.doctor_load_of_acme();

    assert_eq!(code, Some(0));
    assert_eq!(ok, Value::Bool(true));
    assert_eq!(load, serde_json::json!({"status": "loaded", "code": null}));
}

/// An untrusted code plugin that provides a rule file awaits `plugins trust`, a normal state:
/// its load is refused with the code a run reports, `plugin-untrusted`, while `ok` stays true
/// and doctor exits 0. Once `plugins trust` records it, it loads.
#[test]
fn doctor_reports_a_code_plugin_that_awaits_trust_and_stays_ok_until_it_is_trusted() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "code",
        "categories = [\"categories/c.json\"]",
        &[
            ("categories/c.json", category()),
            ("bin/acme", String::new()),
        ],
    );

    let (code, ok, load) = sandbox.doctor_load_of_acme();
    assert_eq!(code, Some(0));
    assert_eq!(ok, Value::Bool(true));
    assert_eq!(
        load,
        serde_json::json!({"status": "refused", "code": "plugin-untrusted"})
    );

    sandbox
        .slopvac()
        .args(["--offline", "plugins", "trust", "acme"])
        .assert()
        .success();
    let (_, _, load) = sandbox.doctor_load_of_acme();
    assert_eq!(load, serde_json::json!({"status": "loaded", "code": null}));
}

/// A plugin that the load refuses for any cause but missing trust fails the check: here a rule
/// takes the id of the built-in term-casing rule. `ok` is false, doctor exits 2 as for every
/// failed check, and the text line names the refusal code.
#[test]
fn doctor_fails_the_check_for_a_plugin_the_load_refuses() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "data",
        "categories = [\"categories/terms.json\"]",
        &[("categories/terms.json", category_with("terms", "casing"))],
    );

    let (code, ok, load) = sandbox.doctor_load_of_acme();

    assert_eq!(code, Some(2));
    assert_eq!(ok, Value::Bool(false));
    assert_eq!(
        load,
        serde_json::json!({"status": "refused", "code": "plugin-rule-id-collision"})
    );
    sandbox
        .slopvac()
        .arg("doctor")
        .assert()
        .code(2)
        .stdout(predicates::str::contains(
            "acme 1.0.0 (data) recorded, refused: plugin-rule-id-collision",
        ))
        .stdout(predicates::str::ends_with("problems found\n"));
}

/// The lock pins the path of a project directory plugin, not its content, so doctor reports it
/// `in-place` before and after an edit, and the load that follows the edit is reported apart, in
/// `load`: an edited rule file that a run loads still loads, and one that a run refuses is
/// refused with the code of the run (doctor.md, section 2.4). Doctor never reports `changed`.
#[test]
fn doctor_reports_an_edited_directory_plugin_in_place_with_the_load_of_its_new_files() {
    let sandbox = Sandbox::new();
    sandbox.install_dir(&[("categories/c.json", category())]);
    let doctor = || {
        let out = sandbox
            .slopvac()
            .args(["doctor", "--format", "json"])
            .output()
            .expect("run");
        let doc: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
        let acme = doc["plugins"]["items"]
            .as_array()
            .and_then(|items| items.iter().find(|p| p["id"] == "acme"))
            .cloned()
            .unwrap_or_default();
        (acme["state"].clone(), acme["load"].clone())
    };
    let before = doctor();
    let category_file = sandbox.project().join("plugins/acme/categories/c.json");
    fs::write(&category_file, category_with("c", "edited")).unwrap();
    let edited = doctor();
    fs::write(&category_file, "{").unwrap();
    let broken = doctor();

    let loaded = json!({ "status": "loaded", "code": null });
    assert_eq!(before, (json!("in-place"), loaded.clone()));
    assert_eq!(edited, (json!("in-place"), loaded));
    assert_eq!(broken.0, json!("in-place"));
    assert_eq!(broken.1["status"], "refused", "{}", broken.1);
}

impl Sandbox {
    /// Data plugin `acme`, listed in the config, that requires code plugin `base`. Both have a
    /// category file, so a load of `acme` needs `base`'s trust answer, and `base` has its
    /// launcher `bin/base`. Both are locked and synced, the shape of
    /// `a_bad_slopvac_trust_entry_stops_lint_for_a_code_plugin_that_a_listed_data_plugin_requires`.
    fn install_data_requiring_code(&self) {
        let base = self.archive(
            "base",
            "code",
            "1.0.0",
            "categories = [\"categories/c.json\"]",
            "[]",
            &[
                ("categories/c.json", category()),
                ("bin/base", String::new()),
            ],
        );
        let acme = self.archive(
            "acme",
            "data",
            "1.0.0",
            "categories = [\"categories/c.json\"]\n\n[[requires]]\nid = \"base\"\nversion = \">=1\"",
            "[]",
            &[("categories/c.json", category())],
        );
        fs::write(
            self.project().join("slopvac.toml"),
            "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nsource = \"dist/acme.tar.gz\"\n",
        )
        .unwrap();
        fs::write(
            self.project().join(".slopvac/plugins.lock"),
            format!(
                "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nkind = \"data\"\n\
                 version = \"1.0.0\"\nslopvac_api = 1\nsource = \"dist/acme.tar.gz\"\n\
                 digest = \"{acme}\"\nrequires = [\"base\"]\n\n[[plugins]]\nid = \"base\"\n\
                 kind = \"code\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
                 source = \"dist/base.tar.gz\"\ndigest = \"{base}\"\n"
            ),
        )
        .unwrap();
        self.slopvac()
            .args(["--offline", "plugins", "sync"])
            .assert()
            .success();
    }
}

/// A data plugin that requires an untrusted code plugin awaits trust for that code plugin, not
/// for itself, because `plugins trust` takes only code plugins. The JSON keeps the code, `ok`
/// stays true, and the text advice names `base`.
#[test]
fn nightly_doctor_names_the_code_plugin_a_data_plugin_awaits_trust_for() {
    let sandbox = Sandbox::new();
    sandbox.install_data_requiring_code();

    let (code, ok, load) = sandbox.doctor_load_of_acme();
    assert_eq!(code, Some(0));
    assert_eq!(ok, Value::Bool(true));
    assert_eq!(
        load,
        serde_json::json!({"status": "refused", "code": "plugin-untrusted"})
    );

    let out = sandbox.slopvac().arg("doctor").output().expect("run");
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert!(
        text.contains(
            "acme 1.0.0 (data) recorded, awaiting trust: run `slopvac plugins trust base`\n"
        ),
        "{text}"
    );
    assert!(!text.contains("plugins trust acme"), "{text}");
}

/// A code plugin whose launcher is missing has the code `plugin-untrusted` in a run, as lint
/// reports it, but no approval clears it: `plugins trust` cannot hash its launch. Doctor reports
/// a refusal, `ok` is false, doctor exits 2, and the text gives no trust advice.
#[test]
fn doctor_fails_the_check_for_a_code_plugin_whose_launcher_is_missing() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "code",
        "categories = [\"categories/c.json\"]",
        &[("categories/c.json", category())],
    );

    let (code, ok, load) = sandbox.doctor_load_of_acme();
    assert_eq!(code, Some(2));
    assert_eq!(ok, Value::Bool(false));
    assert_eq!(
        load,
        serde_json::json!({"status": "refused", "code": "plugin-untrusted"})
    );

    let out = sandbox.slopvac().arg("doctor").output().expect("run");
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(2), "{text}");
    assert!(
        text.contains("acme 1.0.0 (code) recorded, refused: plugin-untrusted\n"),
        "{text}"
    );
    assert!(!text.contains("awaiting trust"), "{text}");
}

/// A plugin tagger may not emit a context tag that a genre of the run declares, here the
/// `security` context of the built-in `security` genre. The plugin does not load, and the run
/// exits 2 with `plugin-tagger-collision`, whose message names the plugin and the tagger and
/// never the pattern.
#[test]
fn a_plugin_tagger_that_emits_a_declared_context_is_refused() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "data",
        "taggers = [\"taggers/t.yaml\"]",
        &[(
            "taggers/t.yaml",
            "schema_version: 3\nid: acme-t\ntag: security\nmatch:\n  - pattern: 'zq-secret'\n"
                .to_owned(),
        )],
    );

    let (code, _, stderr) = sandbox.lint();

    assert_eq!(code, Some(2), "{stderr}");
    assert!(
        stderr.starts_with(
            "error[plugin-tagger-collision]: plugin `acme` is refused: its tagger `acme-t` "
        ),
        "{stderr}"
    );
    assert!(!stderr.contains("zq-secret"), "{stderr}");
}

/// A synced plugin style that does not load as a plugin style, here one that sets the core-only
/// key `genre_settings`, refuses the plugin: the run exits 2 with the style's own code,
/// `config-unknown-key`, and the message names the plugin and the file and holds no file text.
#[test]
fn a_plugin_style_that_does_not_load_exits_2_with_its_code() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "data",
        "styles = [\"styles/s.toml\"]",
        &[(
            "styles/s.toml",
            "schema_version = 3\ngenre_settings = false\nzqsecretkey = 1\n".to_owned(),
        )],
    );

    let (code, _, stderr) = sandbox.lint();

    assert_eq!(code, Some(2), "{stderr}");
    assert!(
        stderr.starts_with(
            "error[config-unknown-key]: plugin `acme` is refused: its style file `styles/s.toml` "
        ),
        "{stderr}"
    );
    assert!(!stderr.contains("zqsecretkey"), "{stderr}");
}

/// A plugin rule file with a misspelled optional key refuses the plugin, and the message names
/// the file, the line and column of the key, and the valid key nearest to it. The key as
/// written is file text, so the message leaves it out.
#[test]
fn a_plugin_rule_file_with_a_misspelled_key_names_its_position_and_the_nearest_key() {
    let sandbox = Sandbox::new();
    let rules = format!(
        "{{\n  \"schema_version\": 3,\n  \"id\": \"c\",\n  \"title\": \"T\",\n  \"description\": \"D\",\n  \"rules\": [\n    {{\n      \"id\": \"hit\",\n      \"name\": \"N\",\n      \"message\": \"Found {{match}}.\",\n      \"severty\": \"warning\",\n      \"match\": {{\"kind\": \"tokens\", \"tokens\": [\"{WORD}\"]}},\n      \"citation\": {{\"source\": \"s\"}}\n    }}\n  ]\n}}\n"
    );
    sandbox.install(
        "data",
        "categories = [\"categories/c.json\"]",
        &[("categories/c.json", rules)],
    );

    let (code, _, stderr) = sandbox.lint();

    assert_eq!(code, Some(2), "{stderr}");
    assert!(
        stderr.contains(
            "categories/c.json:11:7: a key is not one the schema defines; the nearest valid key is `severity`"
        ),
        "{stderr}"
    );
    assert!(!stderr.contains("severty"), "{stderr}");
}

/// A directory plugin that `plugins sync` uses in place loads from that directory: its rule
/// reports (plugins.md, section 3).
#[test]
fn an_in_place_directory_plugin_rule_reports_its_finding() {
    let sandbox = Sandbox::new();
    sandbox.install_dir(&[("categories/c.json", category())]);

    let (_, report, stderr) = sandbox.lint();

    assert!(
        rule_ids(&report).iter().any(|id| id == "acme:c.hit"),
        "no acme:c.hit finding: {report}\n{stderr}"
    );
}

/// The lock pins the path of a data plugin that `plugins sync` uses in place, not its content, so
/// a rule file edited after the lock is the rule that the run loads, with no trust prompt: the
/// trust record names the directory, not its content (plugins.md, sections 5 and 7).
#[test]
fn heavy_an_in_place_directory_plugin_changed_after_the_lock_follows_the_working_tree() {
    let sandbox = Sandbox::new();
    sandbox.install_dir(&[("categories/c.json", category())]);
    let (_, before, _) = sandbox.lint();
    fs::write(
        sandbox.project().join("plugins/acme/categories/c.json"),
        category_with("c", "edited"),
    )
    .unwrap();

    let (code, report, stderr) = sandbox.lint();

    assert_ne!(code, Some(2), "{stderr}");
    let ids = rule_ids(&report);
    assert_ne!(rule_ids(&before), ids, "the edit must change the findings");
    assert!(ids.iter().any(|id| id == "acme:c.edited"), "{report}");
    assert!(!ids.iter().any(|id| id == "acme:c.hit"), "{report}");
}

/// A synced plugin whose installed manifest has another version than its lock entry is refused
/// by the load's manifest check (policies.md, section 3.5, `plugin-manifest-mismatch`). Sync
/// checks only the kind, so a tree whose manifest says 1.1.0 installs under a lock entry for
/// 1.0.0, and the lint load refuses it: the run exits 2, and stderr is the one refusal line,
/// which names the plugin and the field.
#[test]
fn a_manifest_version_other_than_the_lock_exits_2_with_plugin_manifest_mismatch() {
    let sandbox = Sandbox::new();
    let digest = sandbox.archive(
        "acme",
        "data",
        "1.1.0",
        "categories = [\"categories/c.json\"]",
        "[]",
        &[("categories/c.json", category())],
    );
    sandbox.lock_and_sync(&[("acme", "data", "1.0.0", digest)]);

    let (code, _, stderr) = sandbox.lint();

    assert_eq!(code, Some(2), "{stderr}");
    assert_eq!(
        stderr,
        "error[plugin-manifest-mismatch]: plugin `acme`: the installed manifest has another \
         version than the lock\n"
    );
}

/// A plugin that the lock pins but whose tree the store no longer holds is not installed: the
/// run exits 2 with `plugin-not-installed`, and the refusal names no absolute path, though the
/// store sits outside the project (policies.md, section 1.7).
#[test]
fn a_locked_plugin_without_its_store_tree_is_not_installed_and_names_no_absolute_path() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "data",
        "categories = [\"categories/c.json\"]",
        &[("categories/c.json", category())],
    );
    // The store's trees are read-only, so they are moved aside rather than removed.
    let store = sandbox.home().join("data/slopvac");
    fs::rename(store.join("trees"), store.join("trees-aside")).unwrap();

    let (code, report, stderr) = sandbox.lint();

    assert_eq!(code, Some(2), "{stderr}");
    assert!(
        stderr.starts_with("error[plugin-not-installed]: "),
        "{stderr}"
    );
    assert_no_absolute_path(&sandbox, &stderr);
    assert_no_absolute_path(&sandbox, &report.to_string());
}

/// A path whose mode bits the guard restores when it drops, so a failed assertion cannot leave
/// an unreadable entry in the temporary directory.
struct ModeGuard {
    path: PathBuf,
    mode: u32,
}

impl Drop for ModeGuard {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt as _;
        // Best effort: drop may run while a failed assertion unwinds, so it must not panic, and
        // the sandbox's scratch guard makes the tree removable whatever mode is left.
        let _ = fs::set_permissions(&self.path, fs::Permissions::from_mode(self.mode));
    }
}

/// Remove every permission bit of `path`. Returns the guard that restores its mode, or `None`
/// when a child process can still read `probe`, a file at or below `path`. The probe runs in a
/// child because the CLI does: a harness can hold `CAP_DAC_OVERRIDE` that `exec` drops, and only
/// a child sees what the CLI sees. Where the child still reads it (root, or a runner with
/// `CAP_DAC_OVERRIDE`), the case cannot observe the refusal and is skipped.
fn lock_out(path: &std::path::Path, probe: &std::path::Path) -> Option<ModeGuard> {
    use std::os::unix::fs::PermissionsExt as _;
    let mode = fs::metadata(path).unwrap().permissions().mode();
    let guard = ModeGuard {
        path: path.to_path_buf(),
        mode,
    };
    fs::set_permissions(path, fs::Permissions::from_mode(0o000)).unwrap();
    let readable = std::process::Command::new("sh")
        .args(["-c", r#"test -r "$1""#, "sh"])
        .arg(probe)
        .status_fenced()
        .unwrap()
        .success();
    (!readable).then_some(guard)
}

/// An in-place directory plugin that the run cannot read is not taken for one that sync never
/// installed: whether the directory itself or the directory that holds it is unreadable, the
/// run exits 2 with `plugin-store-unreadable`, the plugin adds no rule, and the refusal names
/// no absolute path (policies.md, section 1.7).
#[rstest]
#[case::the_directory("plugins/acme")]
#[case::its_parent("plugins")]
fn an_unreadable_in_place_directory_plugin_exits_2_with_plugin_store_unreadable(
    #[case] locked: &str,
) {
    let sandbox = Sandbox::new();
    sandbox.install_dir(&[("categories/c.json", category())]);
    let locked = sandbox.project().join(locked);
    let probe = sandbox.project().join("plugins/acme/categories/c.json");
    assert!(probe.is_file(), "the fixture holds {}", probe.display());
    let Some(_restore) = lock_out(&locked, &probe) else {
        return;
    };

    let (code, report, stderr) = sandbox.lint();

    assert_eq!(code, Some(2), "{stderr}");
    assert!(
        stderr.starts_with("error[plugin-store-unreadable]: "),
        "{stderr}"
    );
    assert!(
        !rule_ids(&report).iter().any(|id| id.starts_with("acme:")),
        "{report}"
    );
    assert_no_absolute_path(&sandbox, &stderr);
    assert_no_absolute_path(&sandbox, &report.to_string());
}

/// An in-place directory plugin whose path became a link after sync is refused as sync refuses
/// it, and a load reports that refusal as `plugin-store-unreadable` (the link is the typed cause
/// of the error, not part of its text), not as a missing install and not as tampering. The
/// plugin adds no rule.
#[test]
fn a_linked_in_place_directory_plugin_exits_2_with_plugin_store_unreadable() {
    let sandbox = Sandbox::new();
    sandbox.install_dir(&[("categories/c.json", category())]);
    let plugins = sandbox.project().join("plugins");
    let moved = sandbox.project().join("moved");
    fs::rename(plugins.join("acme"), &moved).unwrap();
    std::os::unix::fs::symlink(&moved, plugins.join("acme")).unwrap();

    let (code, report, stderr) = sandbox.lint();

    assert_eq!(code, Some(2), "{stderr}");
    assert!(
        stderr.starts_with("error[plugin-store-unreadable]: "),
        "{stderr}"
    );
    assert!(
        !rule_ids(&report).iter().any(|id| id.starts_with("acme:")),
        "{report}"
    );
    assert_no_absolute_path(&sandbox, &stderr);
}

/// The files under `dir`, at any depth.
fn files_under(dir: &std::path::Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            out.extend(files_under(&path));
        } else {
            out.push(path);
        }
    }
    out
}

/// A cache entry of an installed plugin that the run cannot read, the cached archive or a file
/// of the store tree, makes the run exit 2 with `plugin-store-unreadable`. The cause names a
/// path in the plugin store, outside the project, and the refusal names none
/// (policies.md, section 1.7).
#[rstest]
#[case::the_cached_archive_as_a_directory("archive-directory")]
#[case::the_cached_archive_without_read_permission("archive-denied")]
#[case::a_file_of_the_store_tree("tree-file")]
fn an_unreadable_cache_entry_exits_2_with_plugin_store_unreadable_and_names_no_absolute_path(
    #[case] kind: &str,
) {
    let archive = kind != "tree-file";
    let sandbox = Sandbox::new();
    sandbox.install(
        "data",
        "categories = [\"categories/c.json\"]",
        &[("categories/c.json", category())],
    );
    let bytes = fs::read(sandbox.project().join("dist/acme.tar.gz")).unwrap();
    let store = sandbox.home().join("data/slopvac");
    let entry = files_under(&store)
        .into_iter()
        .find(|path| {
            if archive {
                fs::read(path).is_ok_and(|b| b == bytes)
            } else {
                path.starts_with(store.join("trees")) && path.ends_with("categories/c.json")
            }
        })
        .expect("the store holds the entry");
    let _restore = if kind == "archive-directory" {
        // A directory where the archive was: reading it fails whoever runs the test, and the
        // extractor refuses it as non-regular before it reads any archive byte.
        fs::remove_file(&entry).unwrap();
        fs::create_dir(&entry).unwrap();
        None
    } else {
        // A mode of 000 on a regular file reaches the read error itself (for the tree file, a
        // directory in its place would change the tree digest and report `plugin-tampered`
        // first). A privileged runner reads through the mode, so there the case skips.
        let Some(restore) = lock_out(&entry, &entry) else {
            return;
        };
        Some(restore)
    };

    let (code, report, stderr) = sandbox.lint();

    assert_eq!(code, Some(2), "{stderr}");
    assert!(
        stderr.starts_with("error[plugin-store-unreadable]: "),
        "{stderr}"
    );
    assert_no_absolute_path(&sandbox, &stderr);
    assert_no_absolute_path(&sandbox, &report.to_string());
}

/// An untrusted code plugin that provides no data file, only a provider hook, is not used by
/// lint: the run reports nothing about it, and its exit code and stderr are those of the same
/// run with no plugin listed (plugin-protocol.md, section 1; plugins.md, section 3).
#[test]
fn heavy_an_untrusted_provider_only_code_plugin_leaves_the_lint_result_unchanged() {
    let sandbox = Sandbox::new();
    sandbox.install_with(
        "code",
        "1.0.0",
        "",
        "[{ kind = \"provider\", id = \"review\" }]",
        &[("bin/acme", String::new())],
    );
    let (listed_code, _, listed_stderr) = sandbox.lint();
    fs::write(
        sandbox.project().join("slopvac.toml"),
        "schema_version = 3\n",
    )
    .unwrap();

    let (unlisted_code, _, unlisted_stderr) = sandbox.lint();

    assert_eq!(
        (listed_code, listed_stderr),
        (unlisted_code, unlisted_stderr)
    );
}

/// A Word document whose one paragraph reads `text`: the content types, the package
/// relationship and the main part.
fn docx(text: &str) -> Vec<u8> {
    let main = "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml";
    let rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument";
    let entries = [
        (
            "[Content_Types].xml",
            format!(
                "<?xml version=\"1.0\"?><Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Override PartName=\"/word/document.xml\" ContentType=\"{main}\"/></Types>"
            ),
        ),
        (
            "_rels/.rels",
            format!(
                "<?xml version=\"1.0\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"{rel}\" Target=\"word/document.xml\"/></Relationships>"
            ),
        ),
        (
            "word/document.xml",
            format!(
                "<?xml version=\"1.0\"?><w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:body><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:body></w:document>"
            ),
        ),
    ];
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, data) in entries {
        writer
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(data.as_bytes()).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

/// TM-66 and C1: a lint of a docx does not start a trusted code plugin whose
/// `binary-extractor` hook declares docx. The plugin and the built-in both claim docx and no
/// `[formats]` mapping picks one, so the file stays unchecked with `binary-format-ambiguous` and
/// the run exits 2, while the plugin's command, which records each start in a file, leaves no
/// record: no `binary-extractor/extract` request, and no byte of the container, reaches the plugin.
#[cfg(unix)]
#[test]
fn a_built_in_docx_extraction_starts_no_binary_extractor_plugin() {
    let sandbox = Sandbox::new();
    let record = sandbox.dir.path().join("plugin-started");
    sandbox.install_with(
        "code",
        "1.0.0",
        "",
        "[{ kind = \"binary-extractor\", id = \"office\", formats = [\"docx\"] }]",
        &[(
            "bin/acme",
            format!(
                "#!/bin/sh\necho \"$@\" >> '{}'\ncat >> '{}'\n",
                record.display(),
                record.display()
            ),
        )],
    );
    sandbox
        .slopvac()
        .args(["--offline", "plugins", "trust", "acme"])
        .assert()
        .success();
    fs::write(
        sandbox.project().join("report.docx"),
        docx("We leverage the data."),
    )
    .unwrap();

    let out = sandbox
        .slopvac()
        .args(["lint", "--format", "json", "report.docx"])
        .output()
        .expect("run");

    let report: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{report}\n{stderr}");
    let document = &report["documents"][0];
    assert_eq!(document["findings"], serde_json::json!([]), "{report}");
    assert_eq!(
        document["unchecked"][0]["code"], "binary-format-ambiguous",
        "{report}"
    );
    assert!(!record.exists(), "the plugin was started");
}

/// A plugin rule whose local id is a core rule's, here the term-casing rule `terms.casing`, is
/// refused: the run exits 2 with `plugin-rule-id-collision`, and nothing from the plugin loads.
#[test]
fn a_plugin_rule_with_the_core_term_casing_id_is_refused() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "data",
        "categories = [\"categories/terms.json\"]",
        &[("categories/terms.json", category_with("terms", "casing"))],
    );

    let (code, report, stderr) = sandbox.lint();

    assert_eq!(code, Some(2), "{stderr}");
    assert!(
        stderr.starts_with("error[plugin-rule-id-collision]: "),
        "{stderr}"
    );
    assert!(
        !rule_ids(&report).iter().any(|id| id.starts_with("acme:")),
        "{report}"
    );
}

/// A clash with a core-plugin rule and a clash with a built-in rule outside the core plugin are one
/// class, so the refusal names the lowest qualified id of the two. Plugin `zeta`, listed first,
/// takes the core-plugin id `ai-residue.chat-leakage`, and plugin `alpha` takes the term-casing
/// id `terms.casing`. `alpha:terms.casing` sorts before `zeta:ai-residue.chat-leakage`, so the
/// run exits 2 naming `alpha` and `terms.casing`.
#[test]
fn heavy_a_built_in_clash_and_a_core_plugin_clash_name_the_lowest_qualified_id() {
    let sandbox = Sandbox::new();
    sandbox.install_data(&[
        (
            "zeta",
            "categories = [\"categories/ai-residue.json\"]",
            &[(
                "categories/ai-residue.json",
                category_with("ai-residue", "chat-leakage"),
            )],
        ),
        (
            "alpha",
            "categories = [\"categories/terms.json\"]",
            &[("categories/terms.json", category_with("terms", "casing"))],
        ),
    ]);

    let (code, _, stderr) = sandbox.lint();

    assert_eq!(code, Some(2), "{stderr}");
    assert!(
        stderr.starts_with(
            "error[plugin-rule-id-collision]: plugin `alpha` is refused: its rule `terms.casing` "
        ),
        "{stderr}"
    );
}

/// A plugin category may share the bare id `terms` with the core's, and a rule in it whose id
/// no core rule has loads and reports.
#[test]
fn a_plugin_rule_in_a_terms_category_with_its_own_id_reports_its_finding() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "data",
        "categories = [\"categories/terms.json\"]",
        &[("categories/terms.json", category_with("terms", "spelling"))],
    );

    let (_, report, stderr) = sandbox.lint();

    assert!(
        rule_ids(&report)
            .iter()
            .any(|id| id == "acme:terms.spelling"),
        "no acme:terms.spelling finding: {report}\n{stderr}"
    );
}

/// An update needs new trust: a code plugin trusted at 1.0.0 and then updated to 1.1.0 has a
/// new tree, which the content-addressed store keeps at another root, so no record covers it.
/// The run exits 2 with `plugin-untrusted`, and the plugin adds no rule. A record holds no
/// path, so slopvac cannot tell a moved tree from a new one (threat-model.md, section 5.4).
/// Plugins' ruling (2026-11-29T08:03:37Z) and contract's confirmation on `slopvac-8l4.9.100`
/// settle that an updated plugin reports `plugin-untrusted` at load, not `plugin-hash-mismatch`.
#[test]
fn a_code_plugin_updated_after_trust_needs_new_trust_and_exits_2_with_plugin_untrusted() {
    let sandbox = Sandbox::new();
    let files = [
        ("categories/c.json", category()),
        ("bin/acme", String::new()),
    ];
    let provides = "categories = [\"categories/c.json\"]";
    sandbox.install_with("code", "1.0.0", provides, "[]", &files);
    sandbox
        .slopvac()
        .args(["--offline", "plugins", "trust", "acme"])
        .assert()
        .success();
    sandbox.install_with("code", "1.1.0", provides, "[]", &files);

    let (code, report, stderr) = sandbox.lint();

    assert_eq!(code, Some(2), "{stderr}");
    assert!(stderr.starts_with("error[plugin-untrusted]: "), "{stderr}");
    assert!(
        !rule_ids(&report).iter().any(|id| id.starts_with("acme:")),
        "{report}"
    );
}

/// Trust covers one installation: the same trusted tree with the plugin store moved to another
/// data directory is a tree that no record covers, so the run exits 2 with `plugin-untrusted`,
/// never `plugin-hash-mismatch` (threat model, section 5.4, TM-82).
#[test]
fn a_trusted_code_plugin_in_a_moved_plugin_store_exits_2_with_plugin_untrusted() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "code",
        "categories = [\"categories/c.json\"]",
        &[
            ("categories/c.json", category()),
            ("bin/acme", String::new()),
        ],
    );
    sandbox
        .slopvac()
        .args(["--offline", "plugins", "trust", "acme"])
        .assert()
        .success();
    let moved = sandbox.home().join("moved-data");
    fs::rename(sandbox.home().join("data"), &moved).unwrap();

    let (code, report, stderr) = sandbox.lint_with_data(&moved);

    assert_eq!(code, Some(2), "{stderr}");
    assert!(stderr.starts_with("error[plugin-untrusted]: "), "{stderr}");
    assert!(
        !rule_ids(&report).iter().any(|id| id.starts_with("acme:")),
        "{report}"
    );
}

/// An untrusted code plugin that provides only `prime` snippets gives lint nothing to read, so
/// the run's exit code and stderr are those of the same run with no plugin listed, and nothing
/// from the plugin is reported. That holds for a `prime` entry that a load could not expand
/// (nine nested `{` are over the glob limit of eight), for one glob that matches more files
/// than a load may read (257, over the limit of 256), and for 257 entries that each list one
/// file, because lint expands no `prime` entry and counts none, whether it is listed or matched
/// by a glob.
#[rstest]
#[case::one_file(vec!["prime/n0.md".to_owned()], 1)]
#[case::a_star_glob(vec!["prime/*.md".to_owned()], 2)]
#[case::a_glob_a_load_refuses(vec!["prime/{{{{{{{{{n0.md".to_owned()], 1)]
#[case::more_files_than_a_load_reads(vec!["prime/*.md".to_owned()], 257)]
#[case::more_files_listed_than_a_load_reads(listed_notes(257), 257)]
fn heavy_an_untrusted_prime_only_code_plugin_leaves_the_lint_result_unchanged(
    #[case] entries: Vec<String>,
    #[case] notes: usize,
) {
    let sandbox = Sandbox::new();
    let mut files: Vec<(String, String)> = (0..notes)
        .map(|n| (format!("prime/n{n}.md"), "A note.\n".to_owned()))
        .collect();
    files.push(("bin/acme".to_owned(), String::new()));
    let files: Vec<(&str, String)> = files.iter().map(|(p, t)| (p.as_str(), t.clone())).collect();
    sandbox.install_with(
        "code",
        "1.0.0",
        &format!("prime = [{}]", toml_strings(entries)),
        "[]",
        &files,
    );
    let (listed_code, report, listed_stderr) = sandbox.lint();
    fs::write(
        sandbox.project().join("slopvac.toml"),
        "schema_version = 3\n",
    )
    .unwrap();

    let (unlisted_code, _, unlisted_stderr) = sandbox.lint();

    assert_eq!(
        (listed_code, listed_stderr),
        (unlisted_code, unlisted_stderr)
    );
    assert!(
        !rule_ids(&report).iter().any(|id| id.starts_with("acme:")),
        "{report}"
    );
}

/// `prime/n0.md` to `prime/n{count - 1}.md`, one entry each.
fn listed_notes(count: usize) -> Vec<String> {
    (0..count).map(|n| format!("prime/n{n}.md")).collect()
}

/// The items of a TOML array of strings. The entries hold no quote or backslash.
fn toml_strings(entries: Vec<String>) -> String {
    entries
        .into_iter()
        .map(|entry| format!("\"{entry}\""))
        .collect::<Vec<_>>()
        .join(", ")
}

/// `slopvac prime` prints the `prime` snippet of a synced data plugin that the config lists,
/// after the built-in guidance, labelled with the plugin and the file as data, and exits 0.
#[test]
fn prime_prints_the_snippet_of_a_listed_synced_plugin() {
    let sandbox = Sandbox::new();
    sandbox.install_data(&[(
        "acme",
        "prime = [\"prime/house.md\"]",
        &[(
            "prime/house.md",
            "Spell zorbleflux in lower case.\n".to_owned(),
        )],
    )]);

    let (code, stdout, stderr) = sandbox.run(&["prime"]);

    assert_eq!(code, Some(0), "{stderr}");
    let notes = stdout.find("## Plugin notes").expect(&stdout);
    let snippet = stdout
        .find("Spell zorbleflux in lower case.")
        .expect(&stdout);
    assert!(
        stdout
            .find("slopvac lint")
            .is_some_and(|guide| guide < notes),
        "{stdout}"
    );
    assert!(notes < snippet, "{stdout}");
    assert!(
        stdout[notes..snippet].contains("`acme`")
            && stdout[notes..snippet].contains("prime/house.md"),
        "{stdout}"
    );
}

/// `slopvac prime` loads the listed plugins through the trusted load: an untrusted code plugin
/// whose `prime` list is not empty is refused with `plugin-untrusted` and exit 2, and its snippet
/// is not printed.
#[test]
fn prime_refuses_an_untrusted_code_plugin_with_a_snippet() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "code",
        "prime = [\"prime/house.md\"]",
        &[
            (
                "prime/house.md",
                "Spell zorbleflux in lower case.\n".to_owned(),
            ),
            ("bin/acme", String::new()),
        ],
    );

    let (code, stdout, stderr) = sandbox.run(&["prime"]);

    assert_eq!(code, Some(2), "{stderr}");
    assert!(stderr.starts_with("error[plugin-untrusted]: "), "{stderr}");
    assert!(!stdout.contains("Spell zorbleflux"), "{stdout}");
}

/// An untrusted code plugin that provides one file of any kind lint reads, which is every kind
/// but `prime`, is refused: the run exits 2 with `plugin-untrusted`, and nothing from the
/// plugin is reported. The trust check runs before any of those files is parsed, so each
/// file holds only a placeholder.
#[rstest]
#[case::categories("categories", "categories/c.json")]
#[case::styles("styles", "styles/s.toml")]
#[case::genres("genres", "genres/g.yaml")]
#[case::terms("terms", "terms/t.toml")]
#[case::taggers("taggers", "taggers/t.yaml")]
#[case::configs("configs", "configs/c.toml")]
#[case::blocklists("blocklists", "blocklists/b.yml")]
fn an_untrusted_code_plugin_that_provides_a_file_lint_reads_exits_2_with_plugin_untrusted(
    #[case] kind: &str,
    #[case] file: &str,
) {
    let sandbox = Sandbox::new();
    sandbox.install_with(
        "code",
        "1.0.0",
        &format!("{kind} = [\"{file}\"]"),
        "[]",
        &[
            (file, "placeholder\n".to_owned()),
            ("bin/acme", String::new()),
        ],
    );

    let (code, report, stderr) = sandbox.lint();

    assert_eq!(code, Some(2), "{stderr}");
    assert!(stderr.starts_with("error[plugin-untrusted]: "), "{stderr}");
    assert!(
        !rule_ids(&report).iter().any(|id| id.starts_with("acme:")),
        "{report}"
    );
}
/// The code of the notice for a synced plugin's content that the run does not apply.
const NOT_APPLIED: &str = "plugin-content-not-applied";

/// A style file that sets no level.
const STYLE: &str = "schema_version = 3\ndescription = \"S.\"\n";

/// A genre file with the id `g`.
const GENRE: &str = "schema_version: 3\nid: g\n";

/// A blocklist file with one entry.
const BLOCKLIST: &str =
    "schema_version: 3\nentries:\n  - word: qqq\n    pos: noun\n    reason: R.\n";

/// The `provides` table and the files of a data plugin with a rule, a style, a genre, a terms
/// file, a tagger and a blocklist. Lint applies all of them but the blocklist, and the style only
/// when `styles` lists it. The table lists the kinds in another order than the notice does.
fn every_kind() -> (&'static str, Vec<(&'static str, String)>) {
    (
        "blocklists = [\"blocklists/b.yml\"]\ntaggers = [\"taggers/t.yaml\"]\n\
         terms = [\"terms/t.toml\"]\ngenres = [\"genres/g.yaml\"]\nstyles = [\"styles/s.toml\"]\n\
         categories = [\"categories/c.json\"]",
        vec![
            ("categories/c.json", category()),
            ("styles/s.toml", STYLE.to_owned()),
            ("genres/g.yaml", GENRE.to_owned()),
            (
                "terms/t.toml",
                "schema_version = 3\n\n[[terms]]\nterm = \"Acme\"\n".to_owned(),
            ),
            (
                "taggers/t.yaml",
                "schema_version: 3\nid: acme-t\ntag: acme-note\nmatch:\n  - pattern: 'qqq'\n"
                    .to_owned(),
            ),
            ("blocklists/b.yml", BLOCKLIST.to_owned()),
        ],
    )
}

/// The notice text for plugin `acme` with a file of every kind.
const EVERY_KIND_TEXT: &str = "plugin `acme` provides blocklist \
                               that this run does not apply, so their checks did not run";

/// The notices of `report` with the code [`NOT_APPLIED`].
fn not_applied(report: &Value) -> Vec<Value> {
    report["notices"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|n| n["code"] == NOT_APPLIED)
        .cloned()
        .collect()
}

/// The `data` of each notice of `report` with the code [`NOT_APPLIED`].
fn not_applied_data(report: &Value) -> Vec<Value> {
    not_applied(report)
        .iter()
        .map(|n| n["data"].clone())
        .collect()
}

/// The schema errors of `document` under `validator`.
fn schema_errors(validator: &jsonschema::Validator, document: &Value) -> Vec<String> {
    validator
        .iter_errors(document)
        .map(|e| format!("{}: {e}", e.instance_path()))
        .collect()
}

/// A synced data plugin that provides a style, a genre, a terms file, a tagger and a blocklist
/// gets one warning notice that lists only the blocklist: the run applies the genre, the terms
/// file and the tagger, and a style only when `styles` lists it. Its rule still reports, the
/// report fits the published schema, stderr carries the notice's text, and the run exits 2.
#[test]
fn heavy_a_plugin_with_every_kind_lint_does_not_apply_gives_one_notice_and_lint_exits_2() {
    let sandbox = Sandbox::new();
    let (provides, files) = every_kind();
    sandbox.install("data", provides, &files);

    let (code, report, stderr) = sandbox.lint();

    assert_eq!(
        not_applied(&report),
        [json!({
            "code": NOT_APPLIED,
            "level": "warning",
            "message": EVERY_KIND_TEXT,
            "data": {"plugin": "acme", "kinds": ["blocklist"]},
        })],
        "{report}"
    );
    assert!(
        rule_ids(&report).iter().any(|id| id == "acme:c.hit"),
        "{report}"
    );
    let errors = schema_errors(&support::report_validator(), &report);
    assert!(errors.is_empty(), "{errors:#?}");
    let line = format!("error[{NOT_APPLIED}]: {EVERY_KIND_TEXT}");
    assert!(stderr.lines().any(|l| l == line), "{stderr}");
    assert_eq!(code, Some(2), "{stderr}");
}

/// The text report prints the notice as `notice[<code>]: <message>`.
#[test]
fn the_text_report_prints_the_notice_line() {
    let sandbox = Sandbox::new();
    let (provides, files) = every_kind();
    sandbox.install("data", provides, &files);

    let (_, stdout, stderr) = sandbox.run(&["lint", "doc.md"]);

    let line = format!("notice[{NOT_APPLIED}]: {EVERY_KIND_TEXT}");
    assert!(stdout.lines().any(|l| l == line), "{stdout}\n{stderr}");
}

/// A plugin with rules only, or with rules and `prime` snippets only, gets no notice: lint
/// applies its categories, and `prime` is not lint content. The exit code follows the gate.
#[rstest]
#[case::rules_only("categories = [\"categories/c.json\"]")]
#[case::rules_and_prime("categories = [\"categories/c.json\"]\nprime = [\"prime/p.md\"]")]
fn a_plugin_with_rules_and_no_other_lint_content_gets_no_notice(#[case] provides: &str) {
    let sandbox = Sandbox::new();
    sandbox.install(
        "data",
        provides,
        &[
            ("categories/c.json", category()),
            ("prime/p.md", "A note.\n".to_owned()),
        ],
    );

    let (code, report, stderr) = sandbox.lint();

    assert_eq!(not_applied(&report), Vec::<Value>::new(), "{report}");
    let passed = report["summary"]["passed"].as_bool().expect("a verdict");
    // Exit 0 when the gate passes, 1 when it fails.
    assert_eq!(code, Some(i32::from(!passed)), "{stderr}");
}

/// A listed plugin that provides only a tagger gets no notice, because the run applies its
/// tagger: the tag it sets on the sentence that holds [`WORD`] lets a rule of another plugin
/// that runs `only` in that context report. The run is complete, so the exit code follows the
/// gate, not the run-incomplete exit 2.
#[test]
fn heavy_a_plugin_that_provides_only_a_tagger_gets_no_notice_and_its_tagger_applies() {
    let sandbox = Sandbox::new();
    let gated = format!(
        r#"{{"id":"hit","name":"N","message":"Found {{match}}.","severity":"warning","match":{{"kind":"tokens","tokens":["{WORD}"]}},"contexts":{{"only":["acme-note"]}},"citation":{{"source":"s"}}}}"#
    );
    sandbox.install_data(&[
        (
            "tags",
            "taggers = [\"taggers/t.yaml\"]",
            &[(
                "taggers/t.yaml",
                format!(
                    "schema_version: 3\nid: acme-t\ntag: acme-note\nmatch:\n  - pattern: '{WORD}'\n"
                ),
            )],
        ),
        (
            "rules",
            "categories = [\"categories/c.json\"]",
            &[("categories/c.json", category_with_rules("c", &gated))],
        ),
    ]);

    let (code, report, stderr) = sandbox.lint();

    assert!(
        rule_ids(&report).iter().any(|id| id == "rules:c.hit"),
        "{report}\n{stderr}"
    );
    assert_eq!(not_applied(&report), Vec::<Value>::new(), "{report}");
    assert!(!stderr.contains(NOT_APPLIED), "{stderr}");
    let passed = report["summary"]["passed"].as_bool().expect("a verdict");
    // Exit 0 when the gate passes, 1 when it fails.
    assert_eq!(code, Some(i32::from(!passed)), "{stderr}");
}

/// The notice counts the files that a `provides` glob matches, not the glob itself. A glob that
/// matches a blocklist gives the kind `blocklist`, and a blocklist glob that matches no file
/// adds no notice. Lint does not read a blocklist when it loads the plugin, so only the
/// expanded list can tell the two apart.
#[test]
fn a_glob_counts_the_kinds_of_the_files_it_matches_and_not_a_glob_that_matches_none() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "data",
        "categories = [\"categories/c.json\"]\nterms = [\"terms/*.toml\"]\n\
         blocklists = [\"blocklists/*.yml\"]",
        &[
            ("categories/c.json", category()),
            ("blocklists/b.yml", BLOCKLIST.to_owned()),
        ],
    );

    let (_, report, stderr) = sandbox.lint();

    assert_eq!(
        not_applied_data(&report),
        [json!({"plugin": "acme", "kinds": ["blocklist"]})],
        "{report}\n{stderr}"
    );
}

/// A plugin whose only `provides` glob outside its rule categories matches no file gets no
/// notice, and the exit code follows the gate, not the run-incomplete exit 2.
#[test]
fn heavy_a_plugin_whose_only_other_glob_matches_no_file_gets_no_notice() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "data",
        "categories = [\"categories/c.json\"]\nblocklists = [\"blocklists/*.yml\"]",
        &[("categories/c.json", category())],
    );

    let (code, report, stderr) = sandbox.lint();

    assert_eq!(not_applied(&report), Vec::<Value>::new(), "{report}");
    let passed = report["summary"]["passed"].as_bool().expect("a verdict");
    // Exit 0 when the gate passes, 1 when it fails.
    assert_eq!(code, Some(i32::from(!passed)), "{stderr}");
}

/// Two plugins that each provide content lint does not apply get one notice each, in the order
/// the root config lists them, which is not the order of their ids.
#[test]
fn the_notices_of_two_plugins_follow_the_config_order() {
    let sandbox = Sandbox::new();
    sandbox.install_data(&[
        (
            "zeta",
            "blocklists = [\"blocklists/b.yml\"]",
            &[("blocklists/b.yml", BLOCKLIST.to_owned())],
        ),
        (
            "alpha",
            "blocklists = [\"blocklists/b.yml\"]",
            &[("blocklists/b.yml", BLOCKLIST.to_owned())],
        ),
    ]);

    let (_, report, _) = sandbox.lint();

    assert_eq!(
        not_applied_data(&report),
        [
            json!({"plugin": "zeta", "kinds": ["blocklist"]}),
            json!({"plugin": "alpha", "kinds": ["blocklist"]}),
        ],
        "{report}"
    );
}

/// `--explain-config --format json` lists the same plugin and kinds under
/// `content_not_applied`, the document fits the published schema, and the command exits 0.
#[test]
fn explain_config_json_lists_the_content_not_applied_and_exits_0() {
    let sandbox = Sandbox::new();
    let (provides, files) = every_kind();
    sandbox.install("data", provides, &files);

    let (code, stdout, stderr) =
        sandbox.run(&["lint", "--explain-config", "--format", "json", "doc.md"]);

    let document: Value = serde_json::from_str(&stdout).expect("a JSON document");
    assert_eq!(
        document["content_not_applied"],
        json!([{"plugin": "acme", "kinds": ["blocklist"]}]),
        "{document}"
    );
    let errors = schema_errors(&support::explain_config_validator(), &document);
    assert!(errors.is_empty(), "{errors:#?}");
    assert_eq!(code, Some(0), "{stderr}");
}

/// The text form of `--explain-config` prints one line per plugin with the notice's text, and
/// the command exits 0.
#[test]
fn explain_config_text_prints_the_notice_text_and_exits_0() {
    let sandbox = Sandbox::new();
    let (provides, files) = every_kind();
    sandbox.install("data", provides, &files);

    let (code, stdout, stderr) = sandbox.run(&["lint", "--explain-config", "doc.md"]);

    assert_eq!(
        stdout.lines().filter(|l| *l == EVERY_KIND_TEXT).count(),
        1,
        "{stdout}"
    );
    assert_eq!(code, Some(0), "{stderr}");
}

/// With no plugin content that the run does not apply, the explain-config document has no
/// `content_not_applied` key.
#[test]
fn explain_config_json_leaves_the_key_out_when_nothing_is_dropped() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "data",
        "categories = [\"categories/c.json\"]",
        &[("categories/c.json", category())],
    );

    let (_, stdout, _) = sandbox.run(&["lint", "--explain-config", "--format", "json", "doc.md"]);

    let document: Value = serde_json::from_str(&stdout).expect("a JSON document");
    assert!(document.get("content_not_applied").is_none(), "{document}");
}

/// TM-59 (threat model X6): a plugin cannot turn off another plugin's rule. Plugin `beta`
/// provides a style that sets `acme:c.hit` to `off`, and the root config lists it under
/// `styles`. A plugin's style may set only its own plugin's keys, so the run drops that one and
/// gives a `plugin-setting-ignored` warning naming it, and `acme:c.hit` still reports its one
/// finding on `doc.md`.
#[test]
fn heavy_tm59_a_plugin_style_that_turns_off_another_plugins_rule_gives_the_notice_and_the_rule_still_runs()
 {
    let sandbox = Sandbox::new();
    sandbox.install_data(&[
        (
            "acme",
            "categories = [\"categories/c.json\"]",
            &[("categories/c.json", category())],
        ),
        (
            "beta",
            "styles = [\"styles/quiet.toml\"]",
            &[(
                "styles/quiet.toml",
                "schema_version = 3\ndescription = \"Quiet.\"\n\n[rules]\n\"acme:c.hit\" = \"off\"\n"
                    .to_owned(),
            )],
        ),
    ]);
    let path = sandbox.project().join("slopvac.toml");
    let listed = fs::read_to_string(&path).unwrap();
    let head = "schema_version = 3\n";
    let with_style = format!("{head}styles = [\"beta:quiet\"]\n");
    fs::write(&path, listed.replacen(head, &with_style, 1)).unwrap();

    let (code, report, stderr) = sandbox.lint();

    assert_eq!(
        ignored_settings(&report),
        [json!({"plugin": "beta", "key": "acme:c.hit"})],
        "{report}\n{stderr}"
    );
    assert_eq!(hits(&report), 1, "{report}");
    assert_eq!(not_applied(&report), Vec::<Value>::new(), "{report}");
    // The notice leaves the run complete: the exit follows the gate.
    assert_ne!(code, Some(2), "{stderr}");
}

/// The `data` of each `plugin-setting-ignored` notice of `report`, in report order.
fn ignored_settings(report: &Value) -> Vec<Value> {
    report["notices"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|n| n["code"] == "plugin-setting-ignored")
        .inspect(|n| assert_eq!(n["level"], "warning", "{n}"))
        .map(|n| n["data"].clone())
        .collect()
}

/// The core term-casing rule, which skips a word that the global `terms.allow` lists.
const TERM_CASING: &str = "core:terms.casing";

/// TM-59 (threat model X6) for terms: a plugin's style may not set the global `terms.allow`,
/// which would exempt words from the core rules. The run drops the setting and gives a
/// `plugin-setting-ignored` warning with the key `terms.allow`, and `core:terms.casing` still
/// reports the lower-case `github`, as it does when the style is not listed.
#[test]
fn nightly_a_plugin_style_that_allows_a_word_gives_the_notice_and_core_term_casing_still_reports_it()
 {
    let files = [(
        "styles/loose.toml",
        "schema_version = 3\ndescription = \"Loose.\"\n\n[terms]\nallow = [\"github\"]\n"
            .to_owned(),
    )];
    let listed = acme_with("styles = [\"acme:loose\"]", &files);
    let unlisted = acme_with("", &files);
    for sandbox in [&listed, &unlisted] {
        fs::write(
            sandbox.project().join("doc.md"),
            "# Notes\n\nWe keep the code on github for review.\n",
        )
        .unwrap();
    }

    let (code, report, stderr) = listed.lint();
    let (_, unlisted_report, _) = unlisted.lint();

    assert_ne!(code, Some(2), "{stderr}");
    assert_eq!(
        ignored_settings(&report),
        [json!({"plugin": "acme", "key": "terms.allow"})],
        "{report}\n{stderr}"
    );
    let casing = |report: &Value| -> Vec<Value> {
        report["documents"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|d| d["findings"].as_array().into_iter().flatten())
            .filter(|f| f["rule_id"] == TERM_CASING)
            .map(|f| json!({"line": f["line"], "matched_text": f["matched_text"]}))
            .collect()
    };
    assert_eq!(
        casing(&unlisted_report),
        [json!({"line": 3, "matched_text": "github"})],
        "{unlisted_report}"
    );
    assert_eq!(casing(&report), casing(&unlisted_report), "{report}");
}

/// A plugin genre or style may extend only a preset of its own plugin (threat-model.md, X6). A
/// plugin genre that extends the core tutorial genre is refused at load: the run exits 2 with
/// `config-preset-parent-foreign` and lints nothing, so the core genre's
/// `prose-craft.future-tense = off` never reaches a document.
#[test]
fn a_plugin_genre_that_extends_a_core_genre_is_refused() {
    let sandbox = acme_with(
        "",
        &[(
            "genres/g.yaml",
            "schema_version: 3\nid: g\nextends: [\"core:tutorial\"]\n".to_owned(),
        )],
    );

    let (code, report, stderr) = sandbox.lint();

    assert_eq!(code, Some(2), "{stderr}\n{report}");
    assert!(
        stderr.contains("error[config-preset-parent-foreign]: "),
        "{stderr}"
    );
    assert!(stderr.contains("`acme`"), "{stderr}");
}

/// TM-59 (threat model X6) for a genre: a plugin genre that turns off a core category through
/// the key `core:prose-craft` loses that setting. The run gives a `plugin-setting-ignored`
/// warning, and the core rule still reports on a document of the genre.
#[test]
fn heavy_tm59_a_plugin_genre_that_turns_off_a_core_category_gives_the_notice_and_the_rule_still_runs()
 {
    let sandbox = acme_with(
        "",
        &[(
            "genres/g.yaml",
            "schema_version: 3\nid: g\ncategories:\n  \"core:prose-craft\": \"off\"\n".to_owned(),
        )],
    );
    fs::write(
        sandbox.project().join("doc.md"),
        "---\nslopvac:\n  v: 3\n  genre: acme:g\n---\n# Title\n\nWe utilize this to leverage \
         synergy. It is worth noting that this is a game-changer.\n",
    )
    .unwrap();

    let (code, report, stderr) = sandbox.lint();

    assert_eq!(report_genre(&report), "acme:g", "{report}\n{stderr}");
    assert_ne!(code, Some(2), "{stderr}");
    assert_eq!(
        ignored_settings(&report),
        [json!({"plugin": "acme", "key": "core:prose-craft"})],
        "{report}"
    );
    assert!(
        rule_ids(&report)
            .iter()
            .any(|id| id.starts_with("core:prose-craft.")),
        "{report}"
    );
}

/// TM-59 (threat model X6) for a genre's rule levels: genre `g` of plugin `beta` sets the core
/// rule `core:prose-craft.dead-opener` and plugin `acme`'s rule `acme:c.hit` to `off`. A
/// plugin's genre may set only its own plugin's keys, so the run drops both, gives a
/// `plugin-setting-ignored` warning for each, and both rules still report on a document of the
/// genre.
#[test]
fn tm59_a_plugin_genre_that_turns_off_a_foreign_rule_gives_the_notice_and_the_rule_still_runs() {
    let sandbox = Sandbox::new();
    sandbox.install_data(&[
        (
            "acme",
            "categories = [\"categories/c.json\"]",
            &[("categories/c.json", category())],
        ),
        (
            "beta",
            "genres = [\"genres/g.yaml\"]",
            &[(
                "genres/g.yaml",
                "schema_version: 3\nid: g\nrules:\n  \"core:prose-craft.dead-opener\": \"off\"\n  \
                 \"acme:c.hit\": \"off\"\n"
                    .to_owned(),
            )],
        ),
    ]);
    fs::write(
        sandbox.project().join("doc.md"),
        format!(
            "---\nslopvac:\n  v: 3\n  genre: beta:g\n---\n# Title\n\nIt is worth noting that \
             {WORD} is here.\n"
        ),
    )
    .unwrap();

    let (code, report, stderr) = sandbox.lint();

    assert_eq!(report_genre(&report), "beta:g", "{report}\n{stderr}");
    assert_ne!(code, Some(2), "{stderr}");
    let mut ignored = ignored_settings(&report);
    ignored.sort_by_key(ToString::to_string);
    assert_eq!(
        ignored,
        [
            json!({"plugin": "beta", "key": "acme:c.hit"}),
            json!({"plugin": "beta", "key": "core:prose-craft.dead-opener"}),
        ],
        "{report}"
    );
    assert!(
        rule_ids(&report)
            .iter()
            .any(|id| id == "core:prose-craft.dead-opener"),
        "{report}"
    );
    assert_eq!(hits(&report), 1, "{report}");
}

/// A plugin style applies only when `styles` lists it, as a core style does, so a plugin that
/// provides a style the config does not list gets no notice, and the run is complete.
#[test]
fn heavy_a_plugin_style_that_the_config_does_not_list_gives_no_notice() {
    let sandbox = acme_with("", &[("styles/s.toml", STYLE.to_owned())]);

    let (code, report, stderr) = sandbox.lint();

    assert_complete(code, Some(&report), &stderr);
}

/// How a test damages the cached revocation list.
#[derive(Clone, Copy, Debug)]
enum Damage {
    /// A cached list whose signature does not verify.
    Unverified,
    /// A cached list that the run cannot read: a directory stands where the file belongs.
    Unreadable,
}

/// A cached revocation list that does not verify, or that the run cannot read, stops the load
/// of a data plugin and of a trusted code plugin: the run exits 2 with
/// `revocation-cache-invalid`, the plugin adds no rule, and the output names no absolute path,
/// although the cache sits in the state directory (policies.md, section 1.7). A list that was
/// never fetched is not damaged: with none cached, the plugins load, as
/// `heavy_a_synced_data_plugin_rule_reports_its_finding` and
/// `a_trusted_code_plugin_rule_reports_its_finding` show.
#[rstest]
#[case::data_with_an_unverified_list("data", Damage::Unverified)]
#[case::data_with_an_unreadable_list("data", Damage::Unreadable)]
#[case::trusted_code_with_an_unverified_list("code", Damage::Unverified)]
#[case::trusted_code_with_an_unreadable_list("code", Damage::Unreadable)]
fn a_damaged_cached_revocation_list_exits_2_with_revocation_cache_invalid(
    #[case] kind: &str,
    #[case] damage: Damage,
) {
    let sandbox = Sandbox::new();
    let mut files = vec![("categories/c.json", category())];
    if kind == "code" {
        files.push(("bin/acme", String::new()));
    }
    sandbox.install(kind, "categories = [\"categories/c.json\"]", &files);
    if kind == "code" {
        sandbox
            .slopvac()
            .args(["--offline", "plugins", "trust", "acme"])
            .assert()
            .success();
    }
    let cache = sandbox.home().join("state/slopvac/revocations.json");
    fs::create_dir_all(cache.parent().unwrap()).unwrap();
    match damage {
        Damage::Unverified => fs::write(
            &cache,
            r#"{"schema_version":1,"fetched_at":"2026-11-10T00:00:00Z","statement":"{}","minisig":"x"}"#,
        )
        .unwrap(),
        // A directory at the cache path fails to read for every user, root included, which
        // a mode-000 file does not.
        Damage::Unreadable => fs::create_dir(&cache).unwrap(),
    }

    let out = sandbox
        .slopvac()
        .args(["lint", "--format", "json", "doc.md"])
        .output()
        .expect("run");

    let stdout = String::from_utf8(out.stdout).unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(
        stderr.starts_with("error[revocation-cache-invalid]: "),
        "{stderr}"
    );
    let report = serde_json::from_str(&stdout).unwrap_or(Value::Null);
    assert!(
        !rule_ids(&report).iter().any(|id| id.starts_with("acme:")),
        "{report}"
    );
    assert_no_absolute_path(&sandbox, &stderr);
    assert_no_absolute_path(&sandbox, &stdout);
}

/// The revocation check decides from the lock entry alone, so it runs before the load looks at
/// the installed tree: with a damaged cached list and a changed cached archive, the run exits 2 with
/// `revocation-cache-invalid`, and the same run without the damaged list reports the archive
/// (`docs/contract/policies.md`, the `plugin-tampered` and `revocation-cache-invalid` codes).
#[rstest]
#[case::an_unverified_list(Damage::Unverified)]
#[case::an_unreadable_list(Damage::Unreadable)]
fn heavy_a_damaged_cached_revocation_list_is_reported_before_the_tree_lookup(
    #[case] damage: Damage,
) {
    let sandbox = Sandbox::new();
    sandbox.install(
        "data",
        "categories = [\"categories/c.json\"]",
        &[("categories/c.json", category())],
    );
    // The tree lookup hashes the cached archive against the lock, so a changed archive fails it.
    let bytes = fs::read(sandbox.project().join("dist/acme.tar.gz")).unwrap();
    let store = sandbox.home().join("data/slopvac");
    let archive = files_under(&store)
        .into_iter()
        .find(|path| fs::read(path).is_ok_and(|b| b == bytes))
        .expect("the store holds the archive");
    fs::write(&archive, b"not the archive").unwrap();
    let (tree_code, _, tree_only) = sandbox.lint();
    assert_eq!(tree_code, Some(2), "{tree_only}");
    assert!(
        tree_only.starts_with("error[plugin-tampered]: "),
        "a readable archive with changed bytes is tampered: {tree_only}"
    );

    let cache = sandbox.home().join("state/slopvac/revocations.json");
    fs::create_dir_all(cache.parent().unwrap()).unwrap();
    match damage {
        Damage::Unverified => fs::write(
            &cache,
            r#"{"schema_version":1,"fetched_at":"2026-11-10T00:00:00Z","statement":"{}","minisig":"x"}"#,
        )
        .unwrap(),
        Damage::Unreadable => fs::create_dir(&cache).unwrap(),
    }

    let (code, _, stderr) = sandbox.lint();

    assert_eq!(code, Some(2), "{stderr}");
    assert!(
        stderr.starts_with("error[revocation-cache-invalid]: "),
        "{stderr}"
    );
}

/// A category with `rules`, already-built JSON rule entries, joined by commas.
fn category_with_rules(id: &str, rules: &str) -> String {
    format!(r#"{{"schema_version":3,"id":"{id}","title":"T","description":"D","rules":[{rules}]}}"#)
}

/// A category file with no rules: valid, and it counts toward `plugin-files` without adding
/// any rule toward `plugin-run-rules`.
fn empty_category(id: &str) -> String {
    category_with_rules(id, "")
}

/// A minimal valid rule, distinct by `id`, that compiles to a trivial single-token matcher.
fn minimal_rule(id: &str) -> String {
    format!(
        r#"{{"id":"{id}","name":"N","message":"m","severity":"warning","match":{{"kind":"tokens","tokens":["t-{id}"]}},"citation":{{"source":"s"}}}}"#
    )
}

/// The rule categories of a plugin whose `provides.categories` lists one more file than
/// `plugin-files` allows (256), so the load is refused before it reads any of them
/// (`slopvac_rules::MAX_PLUGIN_FILES`).
fn over_the_file_budget() -> (String, Vec<(String, String)>) {
    const COUNT: usize = 257;
    let provides = format!(
        "categories = [{}]",
        (0..COUNT)
            .map(|i| format!("\"categories/c{i}.json\""))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let files = (0..COUNT)
        .map(|i| {
            (
                format!("categories/c{i}.json"),
                empty_category(&format!("c{i}")),
            )
        })
        .collect();
    (provides, files)
}

/// Two category files of `RULES_PER_FILE` rules each: enough, together with the core plugin's own
/// rules, to cross `plugin-run-rules` (20,000) while each file stays far under the 2 MiB
/// per-file cap, so the refusal is the run budget, not a file size or a per-plugin cap.
fn over_the_run_rule_budget() -> (String, Vec<(String, String)>) {
    const RULES_PER_FILE: usize = 10_500;
    let category = |file_index: usize| -> (String, String) {
        let rules: Vec<String> = (0..RULES_PER_FILE)
            .map(|i| minimal_rule(&format!("r{file_index}-{i}")))
            .collect();
        (
            format!("categories/c{file_index}.json"),
            category_with_rules(&format!("c{file_index}"), &rules.join(",")),
        )
    };
    (
        "categories = [\"categories/c0.json\", \"categories/c1.json\"]".to_owned(),
        vec![category(0), category(1)],
    )
}

/// One category file with one rule of 4,097 tokens, one more than `rule-entries` allows.
fn over_the_rule_entries_budget() -> (String, Vec<(String, String)>) {
    let tokens: Vec<String> = (0..4097).map(|i| format!("\"t{i}\"")).collect();
    let rule = format!(
        r#"{{"id":"r","name":"N","message":"m","severity":"warning","match":{{"kind":"tokens","tokens":[{}]}},"citation":{{"source":"s"}}}}"#,
        tokens.join(",")
    );
    (
        "categories = [\"categories/c.json\"]".to_owned(),
        vec![(
            "categories/c.json".to_owned(),
            category_with_rules("c", &rule),
        )],
    )
}

/// `files` as the borrowed form the install helpers take.
fn borrowed(files: &[(String, String)]) -> Vec<(&str, String)> {
    files.iter().map(|(k, v)| (k.as_str(), v.clone())).collect()
}

/// The directory name of the one plugin tree the store holds. A store tree lives outside the
/// project, so a report shows it as `<external>/<this name>`.
fn the_store_tree(sandbox: &Sandbox) -> String {
    fn walk(dir: &std::path::Path, found: &mut Vec<String>) {
        for entry in fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if !entry.file_type().unwrap().is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with("tree-") {
                found.push(name);
            } else {
                walk(&path, found);
            }
        }
    }
    let mut found = Vec::new();
    walk(&sandbox.home().join("data"), &mut found);
    assert_eq!(found.len(), 1, "store trees: {found:?}");
    found.remove(0)
}

/// Install `fixture` as plugin `acme` from an archive, so the load reads its store tree, and
/// return the report's form of that tree.
fn from_the_store(sandbox: &Sandbox, fixture: (String, Vec<(String, String)>)) -> String {
    let (provides, files) = fixture;
    sandbox.install("data", &provides, &borrowed(&files));
    format!("<external>/{}", the_store_tree(sandbox))
}

/// The manifest of data plugin `id` at 1.0.0 with `provides`.
fn data_manifest(id: &str, provides: &str) -> String {
    format!(
        "schema_version = 3\nid = \"{id}\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
         kind = \"data\"\n\n[provides]\n{provides}\n"
    )
}

/// Write data plugin `id` with `provides` and `files` as the project directory `plugins/<id>`,
/// and return its tree hash, the digest a lock pins for a directory sync uses in place.
fn plugin_dir(sandbox: &Sandbox, id: &str, provides: &str, files: &[(String, String)]) -> String {
    let dir = sandbox.project().join(format!("plugins/{id}"));
    let manifest = data_manifest(id, provides);
    for (name, text) in std::iter::once(&("slopvac-plugin.toml".to_owned(), manifest)).chain(files)
    {
        let path = dir.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    slopvac_plugins::extract::tree_hash_as(&dir, slopvac_plugins::extract::ExecSource::Modes)
        .unwrap()
        .to_string()
}

/// List each `(id, source, digest)` data plugin at 1.0.0 in that order in the config and the
/// lock, sync them, and write `doc.md`.
fn lock_sources_and_sync(sandbox: &Sandbox, entries: &[(&str, String, String)]) {
    let mut config = String::from("schema_version = 3\n");
    let mut lock = String::from("schema_version = 3\n");
    for (id, source, digest) in entries {
        push_fmt(
            &mut config,
            format_args!("\n[[plugins]]\nid = \"{id}\"\nsource = \"{source}\"\n"),
        );
        push_fmt(
            &mut lock,
            format_args!(
                "\n[[plugins]]\nid = \"{id}\"\nkind = \"data\"\nversion = \"1.0.0\"\n\
                 slopvac_api = 1\nsource = \"{source}\"\ndigest = \"{digest}\"\n"
            ),
        );
    }
    fs::write(sandbox.project().join("slopvac.toml"), config).unwrap();
    fs::write(sandbox.project().join(".slopvac/plugins.lock"), lock).unwrap();
    sandbox
        .slopvac()
        .args(["--offline", "plugins", "sync"])
        .assert()
        .success();
    fs::write(
        sandbox.project().join("doc.md"),
        format!("# Title\n\nA {WORD} here.\n"),
    )
    .unwrap();
}

/// Install `fixture` as plugin `acme` in the project directory `plugins/acme`, which sync uses
/// in place, and return the report's form of `shown`, a path under that directory.
fn in_place(sandbox: &Sandbox, fixture: (String, Vec<(String, String)>), shown: &str) -> String {
    let (provides, files) = fixture;
    let digest = plugin_dir(sandbox, "acme", &provides, &files);
    lock_sources_and_sync(sandbox, &[("acme", "plugins/acme".to_owned(), digest)]);
    shown.to_owned()
}

/// `len` bytes of TOML comment lines that compress poorly, from a fixed seed, so an archive of
/// them passes the extraction ratio check.
fn comment_padding(len: usize) -> String {
    let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut out = String::with_capacity(len);
    while out.len() < len {
        let line = (len - out.len()).min(1001);
        if line < 3 {
            out.push_str(&"\n".repeat(line));
            break;
        }
        out.push_str("# ");
        for _ in 0..line - 3 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            out.push(char::from(b"0123456789abcdef"[(state & 0xf) as usize]));
        }
        out.push('\n');
    }
    out
}

/// Plugins `a` to `d` in the project, 36 config files each, then plugin `e` from an archive
/// with a manifest of 255 KiB, under the 256 KiB manifest cap. Returns the report's form of
/// `e`'s store tree.
///
/// Sizes: the files of `a` to `d` are sized so that the core plugin (its manifest and embedded
/// files, as `core_source` holds them), the four manifests and the files come to
/// `plugin-run-bytes` (128 MiB) less half of `e`'s manifest. The run then stays under the
/// budget once `d` loads, and `e`'s manifest crosses it, so the refusal comes at the manifest
/// charge, before the manifest names the plugin. That holds while the core's real charge is
/// within 127.5 KiB of that count. Outside it the refusal names `d`'s directory or does not
/// come, and the test fails on `data.path` or on the exit code.
fn over_the_run_byte_budget_at_a_manifest(sandbox: &Sandbox) -> String {
    // Enough files that each is under the 1 MiB config cap.
    const FILES: usize = 36;
    const MANIFEST_BYTES: usize = 255 * 1024;
    const RUN_BYTES: usize = 128 * 1024 * 1024;
    let core = slopvac_plugin_loader::core_source();
    let core_bytes = core.files().map(|(_, text)| text.len()).sum::<usize>()
        + slopvac_plugin_loader::PluginSource::manifest_text(&core)
            .unwrap()
            .len();
    let provides = format!(
        "configs = [{}]",
        (0..FILES)
            .map(|i| format!("\"configs/c{i}.toml\""))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let manifests: usize = ["a", "b", "c", "d"]
        .iter()
        .map(|id| data_manifest(id, &provides).len())
        .sum();
    let file_total = RUN_BYTES - MANIFEST_BYTES / 2 - core_bytes - manifests;
    let file_bytes = file_total / (4 * FILES);
    let extra = file_total % (4 * FILES);
    assert!(
        file_bytes + extra <= usize::try_from(slopvac_config::MAX_CONFIG_BYTES).unwrap(),
        "a file passes the config cap"
    );
    let head = "schema_version = 3\n";
    let mut entries = Vec::new();
    for (n, id) in ["a", "b", "c", "d"].into_iter().enumerate() {
        let files: Vec<(String, String)> = (0..FILES)
            .map(|i| {
                let len = file_bytes + if n == 0 && i == 0 { extra } else { 0 };
                (
                    format!("configs/c{i}.toml"),
                    format!("{head}{}", comment_padding(len - head.len())),
                )
            })
            .collect();
        let digest = plugin_dir(sandbox, id, &provides, &files);
        entries.push((id, format!("plugins/{id}"), digest));
    }
    let head = "schema_version = 3\nid = \"e\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
                kind = \"data\"\n\n[provides]\n";
    let manifest = format!("{head}{}", comment_padding(MANIFEST_BYTES - head.len()));
    assert_eq!(manifest.len(), MANIFEST_BYTES);
    let archive = targz(&[("slopvac-plugin.toml", manifest)]);
    fs::write(sandbox.project().join("dist/e.tar.gz"), &archive).unwrap();
    entries.push((
        "e",
        "dist/e.tar.gz".to_owned(),
        slopvac_plugins::oci::Digest::of(&archive).to_string(),
    ));
    lock_sources_and_sync(sandbox, &entries);
    format!("<external>/{}", the_store_tree(sandbox))
}

fn per_plugin_files_store(sandbox: &Sandbox) -> String {
    from_the_store(sandbox, over_the_file_budget())
}

fn per_run_rules_store(sandbox: &Sandbox) -> String {
    from_the_store(sandbox, over_the_run_rule_budget())
}

fn per_run_rules_in_place(sandbox: &Sandbox) -> String {
    in_place(sandbox, over_the_run_rule_budget(), "plugins/acme")
}

fn rule_entries_in_place(sandbox: &Sandbox) -> String {
    in_place(
        sandbox,
        over_the_rule_entries_budget(),
        "plugins/acme/categories/c.json",
    )
}

/// A synced plugin load that passes a `rules-budget-exceeded` budget reports the budget it
/// crossed, its limit and where it tripped (lint-report.md, `rules-budget-exceeded`; policies.md,
/// section 1.9): `data.path` is the plugin directory, relative to the root for a directory sync
/// used in place and `<external>/<directory name>` for a store tree, or for `rule-entries` the
/// rule file. The budget name is the one `PluginBudget::as_str` gives, and the report validates
/// against the published schema, which holds the code's `data` to `budget` and `limit`.
#[rstest]
#[case::per_run_rules_in_place(
    per_run_rules_in_place as fn(&Sandbox) -> String,
    "plugin-run-rules",
    slopvac_rules::PluginBudget::RunRules,
    20_000
)]
#[case::rule_entries_in_place(
    rule_entries_in_place as fn(&Sandbox) -> String,
    "rule-entries",
    slopvac_rules::PluginBudget::RuleEntries,
    4096
)]
fn a_synced_plugin_budget_refusal_carries_its_budget_limit_and_path(
    #[case] install: fn(&Sandbox) -> String,
    #[case] budget: &str,
    #[case] named: slopvac_rules::PluginBudget,
    #[case] limit: u64,
) {
    assert_eq!(named.as_str(), budget);
    let sandbox = Sandbox::new();
    let path = install(&sandbox);

    // The case checks a load budget, not the trust command, so trust comes from the hashes the
    // lock pins, and no `plugins trust` run hashes the large trees again.
    let (code, report, stderr) = sandbox.lint_with_trust(sandbox.data_trust_env().as_deref());

    assert_eq!(code, Some(2), "{stderr}");
    assert!(
        stderr.starts_with("error[rules-budget-exceeded]: "),
        "{stderr}"
    );
    let notice = report["notices"]
        .as_array()
        .and_then(|notices| {
            notices
                .iter()
                .find(|n| n["code"] == "rules-budget-exceeded")
        })
        .unwrap_or_else(|| panic!("no rules-budget-exceeded notice: {report}"));
    let errors: Vec<String> = support::report_validator()
        .iter_errors(&report)
        .map(|e| format!("{e} at {}", e.instance_path()))
        .collect();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(
        notice["data"],
        serde_json::json!({"budget": budget, "limit": limit, "path": path}),
        "{report}"
    );
    assert_no_absolute_path(&sandbox, &stderr);
    assert_no_absolute_path(&sandbox, &report.to_string());
}

/// The case of [`a_synced_plugin_budget_refusal_carries_its_budget_limit_and_path`] that takes 1 s or more, for the merge queue.
#[rstest]
#[case::per_plugin_files_store(
    per_plugin_files_store as fn(&Sandbox) -> String,
    "plugin-files",
    slopvac_rules::PluginBudget::Files,
    256
)]
fn heavy_a_synced_plugin_budget_refusal_carries_its_budget_limit_and_path(
    #[case] install: fn(&Sandbox) -> String,
    #[case] budget: &str,
    #[case] named: slopvac_rules::PluginBudget,
    #[case] limit: u64,
) {
    a_synced_plugin_budget_refusal_carries_its_budget_limit_and_path(install, budget, named, limit);
}

// The cases of `a_synced_plugin_budget_refusal_carries_its_budget_limit_and_path` that run in the nightly tier.
#[rstest]
#[case::per_run_rules_store(
    per_run_rules_store as fn(&Sandbox) -> String,
    "plugin-run-rules",
    slopvac_rules::PluginBudget::RunRules,
    20_000
)]
#[case::run_bytes_at_a_manifest_charge(
    over_the_run_byte_budget_at_a_manifest as fn(&Sandbox) -> String,
    "plugin-run-bytes",
    slopvac_rules::PluginBudget::RunBytes,
    134_217_728
)]
fn nightly_a_synced_plugin_budget_refusal_carries_its_budget_limit_and_path(
    #[case] install: fn(&Sandbox) -> String,
    #[case] budget: &str,
    #[case] named: slopvac_rules::PluginBudget,
    #[case] limit: u64,
) {
    a_synced_plugin_budget_refusal_carries_its_budget_limit_and_path(install, budget, named, limit);
}

/// An untrusted code plugin whose content hash `SLOPVAC_TRUST` names loads, and its rule
/// reports. `CI` is unset, so the variable applies outside CI too (policies.md, section 1.4).
#[test]
fn heavy_a_code_plugin_named_in_slopvac_trust_loads_and_its_rule_reports() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "code",
        "categories = [\"categories/c.json\"]",
        &[
            ("categories/c.json", category()),
            ("bin/acme", String::new()),
        ],
    );
    let hash = sandbox.trust_hash_of_acme();

    let (code, report, stderr) = sandbox.lint_with_trust(Some(&hash));

    assert_eq!(code, Some(0), "{stderr}");
    assert!(
        rule_ids(&report).iter().any(|id| id == "acme:c.hit"),
        "no acme:c.hit finding: {report}\n{stderr}"
    );
}

/// `plugins status` reports a code plugin that `SLOPVAC_TRUST` names as trusted by it.
#[test]
fn plugins_status_reports_a_plugin_named_in_slopvac_trust_as_trusted_by_it() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "code",
        "categories = [\"categories/c.json\"]",
        &[
            ("categories/c.json", category()),
            ("bin/acme", String::new()),
        ],
    );
    let hash = sandbox.trust_hash_of_acme();

    let out = sandbox
        .slopvac()
        .env("SLOPVAC_TRUST", &hash)
        .args(["--offline", "plugins", "status"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();

    let text = String::from_utf8(out).unwrap();
    assert!(
        text.lines()
            .any(|l| l.starts_with("acme 1.0.0 (code): ")
                && l.ends_with("; trusted by SLOPVAC_TRUST")),
        "{text}"
    );
}

/// An entry that looks like a secret: `sha256:` and 63 hex digits, one short of a content hash.
const BAD_ENTRY_HEX: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcde";

/// A `SLOPVAC_TRUST` value with a valid hash first and the bad entry second.
fn trust_with_a_bad_second_entry() -> String {
    let valid = slopvac_plugins::oci::Digest::of(b"another plugin");
    format!("{valid}, sha256:{BAD_ENTRY_HEX}")
}

/// Fail when `text` holds the bad entry, its hex digits, or any 8 characters of them.
fn assert_no_byte_of_the_bad_entry(text: &str, stream: &str) {
    assert!(
        !text.contains(BAD_ENTRY_HEX),
        "{stream} shows the entry: {text}"
    );
    for window in BAD_ENTRY_HEX.as_bytes().windows(8) {
        let window = std::str::from_utf8(window).unwrap();
        assert!(
            !text.contains(window),
            "{stream} shows `{window}` of the entry: {text}"
        );
    }
}

/// One bad entry of `SLOPVAC_TRUST` voids the variable: `lint` with a listed code plugin exits 2
/// with `trust-env-invalid`, names the entry by its position and shows no byte of it.
#[test]
fn a_bad_slopvac_trust_entry_stops_lint_with_trust_env_invalid_and_shows_none_of_it() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "code",
        "categories = [\"categories/c.json\"]",
        &[
            ("categories/c.json", category()),
            ("bin/acme", String::new()),
        ],
    );

    let out = sandbox
        .slopvac()
        .env("SLOPVAC_TRUST", trust_with_a_bad_second_entry())
        .args(["lint", "--format", "json", "doc.md"])
        .output()
        .unwrap();

    let stdout = String::from_utf8(out.stdout).unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(stderr.starts_with("error[trust-env-invalid]: "), "{stderr}");
    assert!(stderr.contains("entry 2 of SLOPVAC_TRUST"), "{stderr}");
    assert_no_byte_of_the_bad_entry(&stdout, "stdout");
    assert_no_byte_of_the_bad_entry(&stderr, "stderr");
}

/// The same value stops `plugins status` with exit 2 and the same code.
#[test]
fn a_bad_slopvac_trust_entry_stops_plugins_status_with_trust_env_invalid_and_shows_none_of_it() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "code",
        "categories = [\"categories/c.json\"]",
        &[
            ("categories/c.json", category()),
            ("bin/acme", String::new()),
        ],
    );

    let out = sandbox
        .slopvac()
        .env("SLOPVAC_TRUST", trust_with_a_bad_second_entry())
        .args(["--offline", "plugins", "status"])
        .output()
        .unwrap();

    let stdout = String::from_utf8(out.stdout).unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(stderr.starts_with("error[trust-env-invalid]: "), "{stderr}");
    assert!(stderr.contains("entry 2 of SLOPVAC_TRUST"), "{stderr}");
    assert_no_byte_of_the_bad_entry(&stdout, "stdout");
    assert_no_byte_of_the_bad_entry(&stderr, "stderr");
}

/// A run that lists no plugin needs no trust answer, so a bad entry changes nothing: `lint`
/// exits as it does without the variable.
#[test]
fn heavy_a_bad_slopvac_trust_entry_leaves_lint_with_no_listed_plugin_unchanged() {
    let sandbox = Sandbox::new();
    fs::write(sandbox.project().join("doc.md"), "# Title\n\nPlain text.\n").unwrap();

    let (without, _, _) = sandbox.lint();
    let (with, _, stderr) = sandbox.lint_with_trust(Some("acme"));

    assert_eq!(without, Some(0));
    assert_eq!(with, without, "{stderr}");
}

/// A data plugin needs a trust answer too, so a bad entry stops a run that lists only data
/// plugins with `trust-env-invalid`, as it stops one that lists a code plugin with data files.
#[test]
fn a_bad_slopvac_trust_entry_stops_lint_with_only_data_plugins() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "data",
        "categories = [\"categories/c.json\"]",
        &[("categories/c.json", category())],
    );

    let (code, report, stderr) = sandbox.lint_with_trust(Some(&trust_with_a_bad_second_entry()));

    assert_eq!(code, Some(2), "{stderr}");
    assert!(stderr.contains("error[trust-env-invalid]"), "{stderr}");
    assert!(rule_ids(&report).is_empty(), "{report}");
}

/// A listed data plugin with no trust record is refused: the run exits 2 with
/// `plugin-untrusted`, adds none of its rules, and the refusal names the trust command. Once
/// `plugins trust` records its content hash, its rule reports.
#[test]
fn heavy_an_untrusted_data_plugin_is_refused_until_it_is_trusted() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "data",
        "categories = [\"categories/c.json\"]",
        &[("categories/c.json", category())],
    );
    sandbox
        .slopvac()
        .args(["--offline", "plugins", "untrust", "acme"])
        .assert()
        .success();

    let (code, report, stderr) = sandbox.lint();

    assert_eq!(code, Some(2), "{stderr}");
    let codes: Vec<&str> = report["notices"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|n| n["code"].as_str())
        .collect();
    assert!(codes.contains(&"plugin-untrusted"), "{report}\n{stderr}");
    assert!(rule_ids(&report).is_empty(), "{report}");
    assert!(stderr.contains("slopvac plugins trust"), "{stderr}");

    sandbox.trust("acme");
    let (code, report, stderr) = sandbox.lint();

    assert!(
        rule_ids(&report).iter().any(|id| id == "acme:c.hit"),
        "{code:?} {report}\n{stderr}"
    );
}

/// `plugins trust` of a data plugin checks that plugin's installed tree against the lock, as a
/// load checks it, and no other plugin's. A tree of another plugin that no walk accepts does not
/// stop it, and once its own cached archive is gone, so that a load cannot verify the tree, it
/// exits 2 and records no trust, though the store still records the tree.
#[test]
fn heavy_trust_of_a_data_plugin_verifies_only_its_own_tree_against_the_lock() {
    let sandbox = Sandbox::new();
    let files = [("categories/c.json", category())];
    let provides = "categories = [\"categories/c.json\"]";
    sandbox.install_data(&[("acme", provides, &files), ("beta", provides, &files)]);
    let store = slopvac_plugins::trust::TrustStore::open(sandbox.home().join("state/slopvac"));
    let trusted = |id: &str| {
        store
            .records()
            .unwrap()
            .iter()
            .filter(|r| r.name == id)
            .count()
    };
    for id in ["acme", "beta"] {
        sandbox
            .slopvac()
            .args(["--offline", "plugins", "untrust", id])
            .assert()
            .success();
    }
    let tree = installed_tree_of(&sandbox, "beta");
    fs::set_permissions(&tree, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    std::os::unix::fs::symlink("slopvac-plugin.toml", tree.join("link")).unwrap();

    let other_damaged = sandbox
        .slopvac()
        .args(["--offline", "plugins", "trust", "acme"])
        .output()
        .expect("run");

    assert_eq!(
        other_damaged.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&other_damaged.stderr)
    );
    assert_eq!(trusted("acme"), 1);

    sandbox
        .slopvac()
        .args(["--offline", "plugins", "untrust", "acme"])
        .assert()
        .success();
    let bytes = fs::read(sandbox.project().join("dist/acme.tar.gz")).unwrap();
    let archive = files_under(&sandbox.home().join("data/slopvac"))
        .into_iter()
        .find(|path| fs::read(path).is_ok_and(|b| b == bytes))
        .expect("the store holds the archive");
    fs::remove_file(&archive).unwrap();

    let missing = sandbox
        .slopvac()
        .args(["--offline", "plugins", "trust", "acme"])
        .output()
        .expect("run");

    assert_eq!(missing.status.code(), Some(2));
    assert_eq!(
        trusted("acme"),
        0,
        "trust was recorded for a tree no load verifies"
    );
}

/// The installed store tree of plugin `id`: the directory under the data directory whose
/// manifest names `id`.
fn installed_tree_of(sandbox: &Sandbox, id: &str) -> PathBuf {
    let wanted = format!("id = \"{id}\"");
    files_under(&sandbox.home().join("data"))
        .into_iter()
        .find(|path| {
            path.file_name().is_some_and(|n| n == "slopvac-plugin.toml")
                && fs::read_to_string(path).is_ok_and(|text| text.contains(&wanted))
        })
        .and_then(|path| path.parent().map(PathBuf::from))
        .unwrap_or_else(|| panic!("no installed tree of {id}"))
}
/// entry changes neither its exit code nor its output, even with a code plugin in the lock.
#[rstest::rstest]
#[case::list(&["--offline", "plugins", "list"])]
#[case::sync(&["--offline", "plugins", "sync"])]
fn a_bad_slopvac_trust_entry_leaves_a_plugins_command_that_needs_no_trust_unchanged(
    #[case] args: &[&str],
) {
    let sandbox = Sandbox::new();
    sandbox.install(
        "code",
        "categories = [\"categories/c.json\"]",
        &[
            ("categories/c.json", category()),
            ("bin/acme", String::new()),
        ],
    );

    let without = sandbox.slopvac().args(args).output().unwrap();
    let with = sandbox
        .slopvac()
        .env("SLOPVAC_TRUST", trust_with_a_bad_second_entry())
        .args(args)
        .output()
        .unwrap();

    let stderr = String::from_utf8(with.stderr.clone()).unwrap();
    assert_eq!(with.status.code(), without.status.code(), "{stderr}");
    assert_eq!(with.stdout, without.stdout, "{stderr}");
}

/// `plugins trust` loads a code plugin, so it needs the trust answer: a bad entry stops it with
/// `trust-env-invalid` before it records anything, and shows no byte of the entry.
#[test]
fn a_bad_slopvac_trust_entry_stops_plugins_trust_with_trust_env_invalid_and_shows_none_of_it() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "code",
        "categories = [\"categories/c.json\"]",
        &[
            ("categories/c.json", category()),
            ("bin/acme", String::new()),
        ],
    );

    let out = sandbox
        .slopvac()
        .env("SLOPVAC_TRUST", trust_with_a_bad_second_entry())
        .args(["--offline", "plugins", "trust", "acme"])
        .output()
        .unwrap();

    let stdout = String::from_utf8(out.stdout).unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(stderr.starts_with("error[trust-env-invalid]: "), "{stderr}");
    assert_no_byte_of_the_bad_entry(&stdout, "stdout");
    assert_no_byte_of_the_bad_entry(&stderr, "stderr");
}

/// A `SLOPVAC_TRUST` value that is set and holds invalid UTF-8: a valid hash, then an entry whose
/// last byte is not UTF-8.
fn non_unicode_trust() -> std::ffi::OsString {
    use std::os::unix::ffi::OsStringExt;
    let valid = slopvac_plugins::oci::Digest::of(b"another plugin");
    let mut bytes = format!("{valid} sha256:{BAD_ENTRY_HEX}").into_bytes();
    bytes.push(0xFF);
    std::ffi::OsString::from_vec(bytes)
}

/// A set value of invalid UTF-8 is malformed and counts as set: `plugins status` with a code
/// plugin locked exits 2 with `trust-env-invalid`, names the entry by its position and shows no
/// byte of it.
#[test]
fn a_slopvac_trust_value_that_is_not_unicode_stops_plugins_status_and_shows_none_of_it() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "code",
        "categories = [\"categories/c.json\"]",
        &[
            ("categories/c.json", category()),
            ("bin/acme", String::new()),
        ],
    );

    let out = sandbox
        .slopvac()
        .env("SLOPVAC_TRUST", non_unicode_trust())
        .args(["--offline", "plugins", "status"])
        .output()
        .unwrap();

    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(stderr.starts_with("error[trust-env-invalid]: "), "{stderr}");
    assert!(stderr.contains("entry 2 of SLOPVAC_TRUST"), "{stderr}");
    assert_no_byte_of_the_bad_entry(&stdout, "stdout");
    assert_no_byte_of_the_bad_entry(&stderr, "stderr");
}

/// A command that needs a trust answer reports `trust-env-invalid` before it reads the install:
/// `plugins status` with a broken installed tree and a bad entry still gives that code.
#[test]
fn a_bad_slopvac_trust_entry_comes_before_the_install_check_of_plugins_status() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "code",
        "categories = [\"categories/c.json\"]",
        &[
            ("categories/c.json", category()),
            ("bin/acme", String::new()),
        ],
    );
    sandbox.break_the_installed_tree();

    let out = sandbox
        .slopvac()
        .env("SLOPVAC_TRUST", trust_with_a_bad_second_entry())
        .args(["--offline", "plugins", "status"])
        .output()
        .unwrap();

    let stderr = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(stderr.starts_with("error[trust-env-invalid]: "), "{stderr}");
}

/// A code plugin that lint never reads needs no trust answer, so a bad entry of `SLOPVAC_TRUST`
/// changes nothing: the exit code, the report and stderr equal those of the same run without
/// the variable (plugins.md, section 3). One plugin provides only a provider hook, the other
/// only `prime` snippets.
#[rstest]
#[case::provider_only("", "[{ kind = \"provider\", id = \"review\" }]", &["bin/acme"])]
#[case::prime_only("prime = [\"prime/n0.md\"]", "[]", &["prime/n0.md", "bin/acme"])]
fn heavy_a_bad_slopvac_trust_entry_leaves_lint_unchanged_for_a_code_plugin_lint_never_reads(
    #[case] provides: &str,
    #[case] hooks: &str,
    #[case] names: &[&str],
) {
    let sandbox = Sandbox::new();
    let files: Vec<(&str, String)> = names.iter().map(|n| (*n, "A note.\n".to_owned())).collect();
    sandbox.install_with("code", "1.0.0", provides, hooks, &files);

    let without = sandbox.lint();
    let with = sandbox.lint_with_trust(Some(&trust_with_a_bad_second_entry()));

    assert_eq!(with, without);
}

/// A listed data plugin that requires a code plugin with a category file loads that code
/// plugin too, so the run needs its trust answer: a bad entry stops `lint` with
/// `trust-env-invalid`, names the entry by its position and shows no byte of it.
#[test]
fn a_bad_slopvac_trust_entry_stops_lint_for_a_code_plugin_that_a_listed_data_plugin_requires() {
    let sandbox = Sandbox::new();
    let base = sandbox.archive(
        "base",
        "code",
        "1.0.0",
        "categories = [\"categories/c.json\"]",
        "[]",
        &[
            ("categories/c.json", category()),
            ("bin/base", String::new()),
        ],
    );
    let acme = sandbox.archive(
        "acme",
        "data",
        "1.0.0",
        "categories = [\"categories/c.json\"]\n\n[[requires]]\nid = \"base\"\nversion = \">=1\"",
        "[]",
        &[("categories/c.json", category())],
    );
    fs::write(
        sandbox.project().join("slopvac.toml"),
        "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nsource = \"dist/acme.tar.gz\"\n",
    )
    .unwrap();
    fs::write(
        sandbox.project().join(".slopvac/plugins.lock"),
        format!(
            "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nkind = \"data\"\n\
             version = \"1.0.0\"\nslopvac_api = 1\nsource = \"dist/acme.tar.gz\"\n\
             digest = \"{acme}\"\nrequires = [\"base\"]\n\n[[plugins]]\nid = \"base\"\n\
             kind = \"code\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             source = \"dist/base.tar.gz\"\ndigest = \"{base}\"\n"
        ),
    )
    .unwrap();
    sandbox
        .slopvac()
        .args(["--offline", "plugins", "sync"])
        .assert()
        .success();
    sandbox.trust_data();
    fs::write(
        sandbox.project().join("doc.md"),
        format!("# Title\n\nA {WORD} here.\n"),
    )
    .unwrap();

    let out = sandbox
        .slopvac()
        .env("SLOPVAC_TRUST", trust_with_a_bad_second_entry())
        .args(["lint", "--format", "json", "doc.md"])
        .output()
        .unwrap();

    let stdout = String::from_utf8(out.stdout).unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(stderr.starts_with("error[trust-env-invalid]: "), "{stderr}");
    assert!(stderr.contains("entry 2 of SLOPVAC_TRUST"), "{stderr}");
    assert_no_byte_of_the_bad_entry(&stdout, "stdout");
    assert_no_byte_of_the_bad_entry(&stderr, "stderr");
}

/// The trust answer comes before any plugin file past the manifest is parsed: a trusted code
/// plugin whose category file is not JSON, run with a bad entry, stops `lint` with
/// `trust-env-invalid` and not with the failure of that file. Without the variable the same
/// run fails on the file, so the file is what the order decides.
#[test]
fn a_bad_slopvac_trust_entry_comes_before_the_plugin_files_are_parsed_in_lint() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "code",
        "categories = [\"categories/c.json\"]",
        &[
            ("categories/c.json", "not json\n".to_owned()),
            ("bin/acme", String::new()),
        ],
    );
    sandbox
        .slopvac()
        .args(["--offline", "plugins", "trust", "acme"])
        .assert()
        .success();
    let (plain, _, plain_stderr) = sandbox.lint();
    assert_eq!(plain, Some(2), "{plain_stderr}");
    assert!(
        !plain_stderr.starts_with("error[trust-env-invalid]: "),
        "{plain_stderr}"
    );

    let (code, _, stderr) = sandbox.lint_with_trust(Some(&trust_with_a_bad_second_entry()));

    assert_eq!(code, Some(2), "{stderr}");
    assert!(stderr.starts_with("error[trust-env-invalid]: "), "{stderr}");
}

/// The `lint` command asks a code plugin's trust answer after the checks of its installed files,
/// so a damaged install reports its own code before a bad entry (policies.md:161, section 1.6).
/// A symlink in the store tree, a break that holds for any runner, privileged or not, stops
/// `lint` with `plugin-store-unreadable`, not `trust-env-invalid`, and the output shows no byte of
/// the entry.
#[test]
fn a_damaged_code_plugin_install_reports_plugin_store_unreadable_before_a_bad_slopvac_trust_entry()
{
    let sandbox = Sandbox::new();
    sandbox.install(
        "code",
        "categories = [\"categories/c.json\"]",
        &[
            ("categories/c.json", category()),
            ("bin/acme", String::new()),
        ],
    );
    sandbox.break_the_installed_tree();

    let out = sandbox
        .slopvac()
        .env("SLOPVAC_TRUST", trust_with_a_bad_second_entry())
        .args(["lint", "--format", "json", "doc.md"])
        .output()
        .unwrap();

    let stdout = String::from_utf8(out.stdout).unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(
        stderr.starts_with("error[plugin-store-unreadable]: "),
        "{stderr}"
    );
    assert_no_byte_of_the_bad_entry(&stdout, "stdout");
    assert_no_byte_of_the_bad_entry(&stderr, "stderr");
}

/// Install data plugin `acme` with the genre `genre`, and write `doc.md` with a front-matter
/// block that names `named` as its genre, or none.
fn genre_sandbox(genre: &str, named: Option<&str>) -> Sandbox {
    let sandbox = Sandbox::new();
    sandbox.install(
        "data",
        "genres = [\"genres/g.yaml\"]",
        &[("genres/g.yaml", format!("schema_version: 3\nid: {genre}\n"))],
    );
    let block = named.map_or_else(String::new, |name| {
        format!("---\nslopvac:\n  v: 3\n  genre: {name}\n---\n")
    });
    fs::write(
        sandbox.project().join("doc.md"),
        format!("{block}# Title\n\nA {WORD} here.\n"),
    )
    .unwrap();
    sandbox
}

/// The genre id of the one document of a lint report.
fn report_genre(report: &Value) -> &Value {
    &report["documents"][0]["genre"]["id"]
}

/// Assert that the run refused nothing and reported no plugin content as not applied: it
/// exits 0 with no notice and no `error` line.
fn assert_complete(code: Option<i32>, report: Option<&Value>, stderr: &str) {
    assert_eq!(code, Some(0), "{stderr}");
    assert!(!stderr.contains("error["), "{stderr}");
    if let Some(report) = report {
        assert_eq!(report["notices"], json!([]), "{report}");
    }
}

/// The genre id of the one input of `--explain-config --format json doc.md`, which exits 0 and
/// lists no content that the run does not apply.
fn explained_genre(sandbox: &Sandbox) -> Value {
    let (code, out, stderr) =
        sandbox.run(&["lint", "--explain-config", "--format", "json", "doc.md"]);
    assert_complete(code, None, &stderr);
    let doc: Value = serde_json::from_str(&out).expect("one JSON document");
    assert!(doc.get("content_not_applied").is_none(), "{doc}");
    doc["inputs"][0]["genre"]["id"].clone()
}

/// A document may name a synced plugin's genre qualified, or bare when no other plugin of the run
/// has a genre of that name. The run reports it as `<plugin>:<genre>` in the lint report and in
/// `--explain-config` (config.md, section 1.3.1).
#[rstest]
#[case::qualified("acme:g")]
#[case::bare("g")]
fn heavy_a_plugin_genre_that_a_document_names_is_reported_qualified(
    #[case] named_in_the_document: &str,
) {
    let sandbox = genre_sandbox("g", Some(named_in_the_document));

    let (code, report, stderr) = sandbox.lint();

    assert_complete(code, Some(&report), &stderr);
    assert_eq!(report_genre(&report), "acme:g", "{report}");
    assert_eq!(explained_genre(&sandbox), "acme:g");
}

/// A bare genre name that both the core and a synced plugin define names no genre: the document
/// is not linted and the run exits 2 with `plugin-name-ambiguous`, which names both genres.
#[test]
fn a_bare_genre_name_that_two_plugins_define_is_refused_as_ambiguous() {
    let sandbox = genre_sandbox("reference", Some("reference"));

    let (code, report, stderr) = sandbox.lint();

    assert_eq!(code, Some(2), "{stderr}\n{report}");
    let text = format!("{stderr}{report}");
    assert!(text.contains("error[plugin-name-ambiguous]"), "{text}");
    assert!(report["documents"][0]["genre"].is_null(), "{report}");
    assert!(text.contains("acme:reference"), "{text}");
    assert!(text.contains("core:reference"), "{text}");
}

/// A `[[genres]]` block whose bare genre name both the core and a synced plugin define names
/// no genre, also when the document's front matter picks another genre: the block's contexts
/// still apply to the document, so the run refuses the block's name with
/// `plugin-name-ambiguous` at the block, does not lint the document and exits 2 (config.md,
/// section 1.3.1).
#[test]
fn heavy_an_ambiguous_bare_genre_in_a_genres_block_is_refused_under_another_declared_genre() {
    let sandbox = genre_sandbox("security", Some("core:consumer"));
    let config = sandbox.project().join("slopvac.toml");
    let mut text = fs::read_to_string(&config).unwrap();
    text.push_str("\n[[genres]]\nfiles = [\"doc.md\"]\ngenre = \"security\"\n");
    fs::write(&config, text).unwrap();

    let (code, report, stderr) = sandbox.lint();

    assert_eq!(code, Some(2), "{stderr}\n{report}");
    let text = format!("{stderr}{report}");
    assert!(text.contains("error[plugin-name-ambiguous]"), "{text}");
    // Line 9 of the config is the block's `genre` key, not the front matter's.
    assert!(
        text.contains("plugin-name-ambiguous at slopvac.toml:9:1:"),
        "{text}"
    );
    assert!(report["documents"][0]["genre"].is_null(), "{report}");
    assert!(text.contains("acme:security"), "{text}");
    assert!(text.contains("core:security"), "{text}");
}

/// With a synced plugin's genres in the run, a built-in genre keeps its bare id, whether a
/// document names it bare or qualified, and so does the default genre.
#[rstest]
#[case::bare(Some("reference"), "reference")]
#[case::qualified(Some("core:reference"), "reference")]
#[case::default(None, "consumer")]
fn heavy_a_core_genre_stays_bare_in_a_run_with_plugin_genres(
    #[case] named: Option<&str>,
    #[case] expected: &str,
) {
    let sandbox = genre_sandbox("g", named);

    let (code, report, stderr) = sandbox.lint();

    assert_complete(code, Some(&report), &stderr);
    assert_eq!(report_genre(&report), expected, "{report}");
    assert_eq!(explained_genre(&sandbox), expected);
}

/// With a synced plugin that also defines `informal`, a document that detection assigns to the
/// core genre `informal` keeps that genre's chain: its `relaxed` profile applies, the plugin
/// genre's `categories` do not, and the report names the genre by its bare id.
#[test]
fn heavy_a_detected_core_genre_keeps_its_chain_when_a_plugin_shares_its_name() {
    let sandbox = acme_with(
        "",
        &[
            ("categories/c.json", category()),
            (
                "genres/informal.yaml",
                "schema_version: 3\nid: informal\ncategories:\n  c: \"off\"\n".to_owned(),
            ),
        ],
    );
    let doc = sandbox.project().join("doc.md");
    let text = fs::read_to_string(&doc).unwrap();
    fs::write(&doc, format!("---\nstatus: draft\n---\n{text}")).unwrap();

    let (code, report, stderr) = sandbox.lint();

    assert_eq!(code, Some(0), "{stderr}");
    assert_eq!(report_genre(&report), "informal", "{report}");
    assert_eq!(report["documents"][0]["profile"], "relaxed", "{report}");
    assert_eq!(hits(&report), 1, "{report}");
    assert_eq!(explained_genre(&sandbox), "informal");
}

/// A style of plugin `acme` that sets the bare rule key `c.hit`, which names `acme:c.hit`.
const QUIET: &str =
    "schema_version = 3\ndescription = \"Quiet.\"\n\n[rules]\n\"c.hit\" = \"off\"\n";

/// A genre `g` of plugin `acme` with the strict profile that sets the bare category key
/// `category` to `off`.
fn strict_genre(category: &str) -> String {
    format!("schema_version: 3\nid: g\nprofile: strict\ncategories:\n  {category}: \"off\"\n")
}

/// Install data plugin `acme` with `files`, each listed in `provides` by its directory, and
/// add `config` to the root config before its `[[plugins]]` table.
fn acme_with(config: &str, files: &[(&str, String)]) -> Sandbox {
    let mut provides = String::new();
    for table in ["categories", "styles", "genres"] {
        let listed: Vec<String> = files
            .iter()
            .filter(|(path, _)| path.starts_with(&format!("{table}/")))
            .map(|(path, _)| format!("{path:?}"))
            .collect();
        if !listed.is_empty() {
            push_fmt(
                &mut provides,
                format_args!("{table} = [{}]\n", listed.join(", ")),
            );
        }
    }
    let sandbox = Sandbox::new();
    sandbox.install("data", &provides, files);
    let path = sandbox.project().join("slopvac.toml");
    let listed = fs::read_to_string(&path).unwrap();
    let head = "schema_version = 3\n";
    fs::write(
        &path,
        listed.replacen(head, &format!("{head}{config}\n"), 1),
    )
    .unwrap();
    sandbox
}

/// How many findings of `acme:c.hit` a lint report holds.
fn hits(report: &Value) -> usize {
    rule_ids(report)
        .iter()
        .filter(|id| *id == "acme:c.hit")
        .count()
}

/// A style of a synced plugin that the config lists under `styles`, qualified or bare, applies:
/// its bare rule key names the plugin's own rule, which it turns off (config.md, section 1.3.1).
/// The same plugin without the style listed reports the rule's one finding, so the run that
/// lists it linted the document and the style is what turned the rule off.
#[rstest]
#[case::qualified("acme:quiet")]
#[case::bare("quiet")]
fn nightly_a_plugin_style_that_the_config_lists_applies(#[case] listed: &str) {
    let files = [
        ("categories/c.json", category()),
        ("styles/quiet.toml", QUIET.to_owned()),
    ];
    let sandbox = acme_with(&format!("styles = [{listed:?}]"), &files);
    let unlisted = acme_with("", &files);

    let (code, report, stderr) = sandbox.lint();
    let (unlisted_code, unlisted_report, unlisted_stderr) = unlisted.lint();

    assert_complete(code, Some(&report), &stderr);
    assert_eq!(
        report["documents"].as_array().map(Vec::len),
        Some(1),
        "{report}"
    );
    assert_eq!(hits(&report), 0, "{report}");
    assert_eq!(unlisted_code, Some(0), "{unlisted_stderr}");
    assert_eq!(hits(&unlisted_report), 1, "{unlisted_report}");
}

/// `rules` and `explain` read the same synced plugins and presets as `lint`: a config that names
/// a synced plugin's style is accepted by all three, and `rules` and `explain` know the plugin's
/// rule.
#[test]
fn nightly_lint_rules_and_explain_accept_a_config_that_names_a_synced_style() {
    let sandbox = acme_with(
        "styles = [\"acme:quiet\"]",
        &[
            ("categories/c.json", category()),
            ("styles/quiet.toml", QUIET.to_owned()),
        ],
    );

    let (code, report, stderr) = sandbox.lint();
    assert_complete(code, Some(&report), &stderr);
    for args in [&["rules"][..], &["explain", "acme:c.hit"]] {
        let (code, out, stderr) = sandbox.run(args);
        assert_eq!(code, Some(0), "{args:?}: {stderr}");
        assert!(!stderr.contains("error["), "{args:?}: {stderr}");
        assert!(out.contains("acme:c.hit"), "{args:?}: {out}");
    }
}

/// `rules --genre` resolves the genre through the run's plugins, the core included: a bare
/// name that both define is refused with `plugin-name-ambiguous`, which names both genres. A
/// plugin genre, qualified or bare, matches a category's `recommended_for` by its key
/// `acme:g`, so the plugin category that lists the bare `g` is not kept. A core-only name
/// filters as before.
#[rstest]
#[case::ambiguous("reference", Some("plugin-name-ambiguous"), false)]
#[case::qualified("acme:g", None, false)]
#[case::plugin_only("g", None, false)]
#[case::core_only("consumer", None, true)]
fn rules_genre_resolves_through_the_run_plugins(
    #[case] genre: &str,
    #[case] refused: Option<&str>,
    #[case] core_rules: bool,
) {
    // The category lists the bare `g` and its rule has no `applies_to`: only `recommended_for`
    // can drop it.
    let recommended = recommended_for_category(&["g"]);
    let sandbox = acme_with(
        "",
        &[
            ("categories/c.json", recommended),
            ("genres/g.yaml", "schema_version: 3\nid: g\n".to_owned()),
            (
                "genres/reference.yaml",
                "schema_version: 3\nid: reference\n".to_owned(),
            ),
        ],
    );

    let (code, out, stderr) = sandbox.run(&["rules", "--genre", genre, "--format", "json"]);

    if let Some(refused) = refused {
        assert_eq!(code, Some(2), "{stderr}\n{out}");
        assert!(stderr.contains(&format!("error[{refused}]")), "{stderr}");
        assert!(stderr.contains("acme:reference"), "{stderr}");
        assert!(stderr.contains("core:reference"), "{stderr}");
        return;
    }
    assert_eq!(code, Some(0), "{stderr}");
    let doc: Value = serde_json::from_str(&out).expect("one JSON document");
    let ids: Vec<&str> = doc["rules"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["id"].as_str())
        .collect();
    assert!(!ids.contains(&"acme:c.hit"), "{ids:?}");
    assert_eq!(!ids.is_empty(), core_rules, "{ids:?}");
}

/// A bare `applies_to.genres` entry names a core genre only, in `rules --genre` too. The
/// category also lists the bare `g`, so the plugin genre `acme:g` keeps the rule only if the
/// matching strips the plugin namespace.
#[test]
fn rules_genre_drops_a_rule_restricted_to_a_bare_genre_for_the_plugin_genre() {
    let sandbox = acme_with(
        "",
        &[
            (
                "categories/c.json",
                recommended_for_category(&["consumer", "g"]).replacen(
                    r#""severity":"warning","#,
                    r#""severity":"warning","applies_to":{"genres":["g"]},"#,
                    1,
                ),
            ),
            ("genres/g.yaml", "schema_version: 3\nid: g\n".to_owned()),
        ],
    );

    assert!(!listed_rules(&sandbox, "acme:g").contains(&"acme:c.hit".to_owned()));
    // The rule is restricted to `g`, so a core genre that the category lists drops it too.
    assert!(!listed_rules(&sandbox, "consumer").contains(&"acme:c.hit".to_owned()));
}

/// Control for the two tests around it: a category and a rule that name the core genre
/// `consumer` are listed under `rules --genre consumer`, with `recommended_for` alone and with
/// `applies_to` as well, so the absences above come from the plugin genre and not from a broken
/// fixture.
#[rstest]
#[case::recommended_for_only(false)]
#[case::with_applies_to(true)]
fn rules_genre_lists_a_rule_that_names_the_core_genre(#[case] restricted: bool) {
    let mut category = recommended_for_category(&["consumer"]);
    if restricted {
        category = category.replacen(
            r#""severity":"warning","#,
            r#""severity":"warning","applies_to":{"genres":["consumer"]},"#,
            1,
        );
    }
    let sandbox = acme_with(
        "",
        &[
            ("categories/c.json", category),
            ("genres/g.yaml", "schema_version: 3\nid: g\n".to_owned()),
        ],
    );

    assert!(listed_rules(&sandbox, "consumer").contains(&"acme:c.hit".to_owned()));
}

/// A recommendation inherits through `extends`, but `applies_to.genres` matches only the
/// requested genre. The category recommends `consumer` and its rule is restricted to `consumer`,
/// so `how-to` (which extends `consumer`) inherits the category and still drops the rule until
/// `--include-excluded` is given.
#[test]
fn nightly_rules_genre_inherits_the_category_but_not_a_parent_only_rule_restriction() {
    let category = recommended_for_category(&["consumer"]).replacen(
        r#""severity":"warning","#,
        r#""severity":"warning","applies_to":{"genres":["consumer"]},"#,
        1,
    );
    let sandbox = acme_with(
        "",
        &[
            ("categories/c.json", category),
            ("genres/g.yaml", "schema_version: 3\nid: g\n".to_owned()),
        ],
    );

    let consumer = snap_rule_ids(&sandbox, &["--genre", "consumer"]);
    let how_to = snap_rule_ids(&sandbox, &["--genre", "how-to"]);
    let included = snap_rule_ids(&sandbox, &["--genre", "how-to", "--include-excluded"]);
    assert!(consumer.iter().any(|id| id == "acme:c.hit"), "{consumer:?}");
    assert!(!how_to.iter().any(|id| id == "acme:c.hit"), "{how_to:?}");
    assert!(included.iter().any(|id| id == "acme:c.hit"), "{included:?}");
}

/// The plugin category `c` with `recommended_for` set and no `applies_to` on its rule.
fn recommended_for_category(genres: &[&str]) -> String {
    let list = genres
        .iter()
        .map(|g| format!("\"{g}\""))
        .collect::<Vec<_>>()
        .join(",");
    category().replacen(
        r#""description":"D","#,
        &format!(r#""description":"D","recommended_for":[{list}],"#),
        1,
    )
}

/// The `rules[].id` array of `slopvac rules <args> --format json`, run with snapbox in the
/// sandbox, which must exit 0.
fn snap_rule_ids(sandbox: &Sandbox, args: &[&str]) -> Vec<String> {
    let home = sandbox.home();
    let out = snapbox::cmd::Command::new(snapbox::cmd::cargo_bin!("slopvac"))
        .current_dir(sandbox.project())
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env("HOME", &home)
        .env("XDG_CACHE_HOME", home.join("cache"))
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_DATA_HOME", home.join("data"))
        .env("XDG_STATE_HOME", home.join("state"))
        .env("NO_COLOR", "1")
        .arg("rules")
        .args(args)
        .args(["--format", "json"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let doc: Value = serde_json::from_slice(&out).expect("one JSON document");
    doc["rules"]
        .as_array()
        .expect("rules array")
        .iter()
        .filter_map(|r| r["id"].as_str().map(str::to_owned))
        .collect()
}

/// The ids that `rules --genre <genre>` lists, which must exit 0.
fn listed_rules(sandbox: &Sandbox, genre: &str) -> Vec<String> {
    let (code, out, stderr) = sandbox.run(&["rules", "--genre", genre, "--format", "json"]);
    assert_eq!(code, Some(0), "{stderr}");
    let doc: Value = serde_json::from_str(&out).expect("one JSON document");
    doc["rules"]
        .as_array()
        .expect("rules array")
        .iter()
        .filter_map(|r| r["id"].as_str().map(str::to_owned))
        .collect()
}

/// A bare `applies_to.genres` entry names a core genre only: a document of the plugin genre
/// `acme:g` gets no finding from a rule restricted to the bare `g`.
#[test]
fn a_rule_restricted_to_a_bare_genre_skips_a_document_of_the_plugin_genre() {
    let sandbox = acme_with(
        "[[genres]]\nfiles = [\"doc.md\"]\ngenre = \"acme:g\"\n",
        &[
            ("categories/c.json", restricted_to_bare_g_category()),
            ("genres/g.yaml", "schema_version: 3\nid: g\n".to_owned()),
        ],
    );

    let (code, report, stderr) = sandbox.lint();

    assert_eq!(code, Some(0), "{stderr}");
    assert_eq!(report_genre(&report), "acme:g", "{report}");
    assert_eq!(hits(&report), 0, "{report}");
}

/// The plugin category `c`, whose one rule applies to the bare genre `g` only.
fn restricted_to_bare_g_category() -> String {
    category().replacen(
        r#""severity":"warning","#,
        r#""severity":"warning","applies_to":{"genres":["g"]},"#,
        1,
    )
}

/// A bare style name that both the core and a synced plugin define names no style, whether
/// the config lists it or a listed style extends it. `lint`, `--explain-config`, `rules` and
/// `explain` refuse it with `plugin-name-ambiguous`, which names both styles, and exit 2
/// (plugins.md, section 2), even after a listed name that names no style.
#[rstest]
#[case::listed("styles = [\"google\"]", "google")]
#[case::parent("styles = [\"acme:loud\"]", "google")]
#[case::after_unknown("styles = [\"missing\", \"google\"]", "google")]
#[case::parent_after_unknown("styles = [\"acme:loud\"]", "missing\", \"google")]
#[case::parent_before_unknown("styles = [\"acme:loud\"]", "google\", \"missing")]
fn nightly_a_bare_style_name_that_two_plugins_define_is_refused_as_ambiguous(
    #[case] config: &str,
    #[case] extends: &str,
) {
    let sandbox = acme_with(
        config,
        &[
            ("categories/c.json", category()),
            ("styles/google.toml", QUIET.to_owned()),
            (
                "styles/loud.toml",
                format!("schema_version = 3\ndescription = \"Loud.\"\nextends = [\"{extends}\"]\n"),
            ),
        ],
    );

    for args in [
        &["lint", "doc.md"][..],
        &["lint", "--explain-config", "doc.md"],
        &["rules"],
        &["explain", "acme:c.hit"],
    ] {
        let (code, out, stderr) = sandbox.run(args);
        assert_eq!(code, Some(2), "{args:?}: {stderr}\n{out}");
        assert!(
            stderr.contains("error[plugin-name-ambiguous]"),
            "{args:?}: {stderr}"
        );
        assert!(stderr.contains("acme:google"), "{args:?}: {stderr}");
        assert!(stderr.contains("core:google"), "{args:?}: {stderr}");
    }
}

/// A plugin genre that the config assigns in `[[genres]]`, or that the document names, applies
/// its `categories` through the genre chain: the bare category key `c` turns the plugin's own
/// category off. Its `profile` is a global setting that sets the core gates and budgets, so the
/// run drops it with a `plugin-setting-ignored` warning that names the key `profile`, the
/// document keeps its default profile, and the run exits 0.
#[rstest]
#[case::config("[[genres]]\nfiles = [\"doc.md\"]\ngenre = \"acme:g\"\n", None)]
#[case::front_matter("", Some("acme:g"))]
fn heavy_a_plugin_genre_applies_its_categories_and_its_profile_is_ignored(
    #[case] config: &str,
    #[case] named: Option<&str>,
) {
    let sandbox = acme_with(
        config,
        &[
            ("categories/c.json", category()),
            ("genres/g.yaml", strict_genre("c")),
        ],
    );
    if let Some(name) = named {
        let doc = sandbox.project().join("doc.md");
        let text = fs::read_to_string(&doc).unwrap();
        let block = format!("---\nslopvac:\n  v: 3\n  genre: {name}\n---\n");
        fs::write(&doc, format!("{block}{text}")).unwrap();
    }

    let (code, report, stderr) = sandbox.lint();

    assert_eq!(code, Some(0), "{stderr}");
    assert_eq!(report_genre(&report), "acme:g", "{report}");
    assert_eq!(
        ignored_settings(&report),
        [json!({"plugin": "acme", "key": "profile"})],
        "{report}"
    );
    assert_ne!(report["documents"][0]["profile"], "strict", "{report}");
    assert!(report["documents"][0]["profile"].is_string(), "{report}");
    assert_eq!(hits(&report), 0, "{report}");
}

/// A bare category key in a plugin's genre or style names the plugin's own category. When the
/// plugin has none of that name, the run refuses the key with `config-unknown-category`, as it
/// refuses the key in a config file.
#[rstest]
#[case::genre("genres/g.yaml", strict_genre("hedging"), "")]
#[case::style(
    "styles/quiet.toml",
    "schema_version = 3\ndescription = \"Q.\"\n\n[categories]\nhedging = \"off\"\n".to_owned(),
    "styles = [\"acme:quiet\"]"
)]
fn a_plugin_layer_key_that_names_no_category_of_its_plugin_is_refused(
    #[case] path: &str,
    #[case] text: String,
    #[case] config: &str,
) {
    let sandbox = acme_with(config, &[("categories/c.json", category()), (path, text)]);

    let (code, report, stderr) = sandbox.lint();

    assert_eq!(code, Some(2), "{stderr}\n{report}");
    assert!(
        stderr.contains("error[config-unknown-category]"),
        "{stderr}"
    );
    assert!(stderr.contains("acme:hedging"), "{stderr}");
}

/// A style, genre or config that the config names under a plugin the run does not list is
/// refused with the code that names the kind of reference, and the run exits 2.
#[rstest]
#[case::style("styles = [\"zeta:quiet\"]", "unknown-style")]
#[case::genre(
    "[[genres]]\nfiles = [\"doc.md\"]\ngenre = \"zeta:g\"\n",
    "config-invalid-value"
)]
#[case::extends("extends = [\"zeta:base\"]", "config-extends-missing")]
fn a_reference_to_a_plugin_the_run_does_not_list_is_refused(
    #[case] config: &str,
    #[case] code: &str,
) {
    let sandbox = acme_with(
        config,
        &[
            ("categories/c.json", category()),
            ("genres/g.yaml", strict_genre("c")),
        ],
    );

    let (exit, report, stderr) = sandbox.lint();

    assert_eq!(exit, Some(2), "{stderr}\n{report}");
    assert!(stderr.contains(&format!("error[{code}]")), "{stderr}");
}

/// A genre `id` whose one text signal matches [`WORD`], with the same score as any other genre
/// that this function writes.
fn word_genre(id: &str) -> String {
    format!(
        "schema_version: 3\nid: {id}\ndetect:\n  min_score: 1\n  signals:\n    - {{kind: text, pattern: '{WORD}', weight: 5}}\n"
    )
}

/// A detection tie goes to the genre of the plugin listed last in the config (plugins.md,
/// section 4), whatever order the dependencies load in. The config lists `alpha` before
/// `beta`, and `alpha` requires `beta`, so `beta` loads first. Both genres score the same on
/// `doc.md`, and `beta:gb` wins.
#[test]
fn a_detection_tie_goes_to_the_plugin_listed_last_and_not_the_one_loaded_last() {
    let sandbox = Sandbox::new();
    let alpha = sandbox.archive(
        "alpha",
        "data",
        "1.0.0",
        "genres = [\"genres/g.yaml\"]\n\n[[requires]]\nid = \"beta\"\nversion = \">=1\"",
        "[]",
        &[("genres/g.yaml", word_genre("ga"))],
    );
    let beta = sandbox.archive(
        "beta",
        "data",
        "1.0.0",
        "genres = [\"genres/g.yaml\"]",
        "[]",
        &[("genres/g.yaml", word_genre("gb"))],
    );
    let mut config = String::from("schema_version = 3\n");
    let mut lock = String::from("schema_version = 3\n");
    for (id, digest, requires) in [("alpha", alpha, "\"beta\""), ("beta", beta, "")] {
        push_fmt(
            &mut config,
            format_args!("\n[[plugins]]\nid = \"{id}\"\nsource = \"dist/{id}.tar.gz\"\n"),
        );
        push_fmt(
            &mut lock,
            format_args!(
                "\n[[plugins]]\nid = \"{id}\"\nkind = \"data\"\nversion = \"1.0.0\"\n\
                 slopvac_api = 1\nsource = \"dist/{id}.tar.gz\"\ndigest = \"{digest}\"\n\
                 requires = [{requires}]\n"
            ),
        );
    }
    fs::write(sandbox.project().join("slopvac.toml"), config).unwrap();
    fs::write(sandbox.project().join(".slopvac/plugins.lock"), lock).unwrap();
    sandbox
        .slopvac()
        .args(["--offline", "plugins", "sync"])
        .assert()
        .success();
    sandbox.trust_data();
    fs::write(
        sandbox.project().join("doc.md"),
        format!("# Title\n\nA {WORD} here.\n"),
    )
    .unwrap();

    let (_, report, stderr) = sandbox.lint();

    assert_eq!(report_genre(&report), "beta:gb", "{report}\n{stderr}");
}

/// The matched text and the corrected spelling of each term-casing finding in `report`, in
/// report order.
fn casing_fixes(report: &Value) -> Vec<(String, String)> {
    report["documents"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|d| d["findings"].as_array().into_iter().flatten())
        .filter(|f| f["rule_id"] == "core:terms.casing")
        .map(|f| {
            (
                f["matched_text"].as_str().unwrap_or_default().to_owned(),
                f["fix"]["edits"][0]["text"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
            )
        })
        .collect()
}

/// A terms file of a listed plugin applies: its term flags a spelling that differs from it,
/// and the plugin gets no `plugin-content-not-applied` notice.
#[test]
fn heavy_a_plugin_term_flags_a_wrong_spelling() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "data",
        "terms = [\"terms/t.toml\"]",
        &[(
            "terms/t.toml",
            "schema_version = 3\n\n[[terms]]\nterm = \"ZorbleFlux\"\n".to_owned(),
        )],
    );

    let (_, report, stderr) = sandbox.lint();

    assert_eq!(
        casing_fixes(&report),
        [("zorbleflux".to_owned(), "ZorbleFlux".to_owned())],
        "{report}\n{stderr}"
    );
    assert_eq!(not_applied(&report), Vec::<Value>::new(), "{report}");
}

/// A listed plugin that provides only a terms file gets no notice, and a run with no finding
/// exits 0.
#[test]
fn heavy_a_terms_only_plugin_gets_no_notice_and_a_clean_run_exits_0() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "data",
        "terms = [\"terms/t.toml\"]",
        &[(
            "terms/t.toml",
            "schema_version = 3\n\n[[terms]]\nterm = \"ZorbleFlux\"\n".to_owned(),
        )],
    );
    fs::write(
        sandbox.project().join("doc.md"),
        "# Title\n\nA ZorbleFlux here.\n",
    )
    .unwrap();

    let (code, report, stderr) = sandbox.lint();

    assert_eq!(not_applied(&report), Vec::<Value>::new(), "{report}");
    assert!(!stderr.contains(NOT_APPLIED), "{stderr}");
    assert_eq!(rule_ids(&report), Vec::<String>::new(), "{report}");
    assert_eq!(code, Some(0), "{report}\n{stderr}");
}

/// A listed plugin's terms file from a newer slopvac stops the run with the version found, the
/// version this build reads and the upgrade advice of the running binary, which no channel owns
/// here, so the releases page.
#[test]
fn a_plugin_terms_file_from_a_newer_slopvac_gets_the_upgrade_advice() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "data",
        "terms = [\"terms/t.toml\"]",
        &[(
            "terms/t.toml",
            "schema_version = 4\n\n[[terms]]\nterm = \"ZorbleFlux\"\n".to_owned(),
        )],
    );
    fs::write(sandbox.project().join("doc.md"), "# Title\n\nText.\n").unwrap();

    let (code, report, stderr) = sandbox.lint();

    assert_eq!(code, Some(2), "{report}\n{stderr}");
    let error = stderr
        .lines()
        .find(|line| line.starts_with("error[terms-invalid]"))
        .unwrap_or_else(|| panic!("{stderr}"));
    assert!(error.contains("plugin:acme/terms/t.toml"), "{error}");
    assert!(error.contains("`schema_version` that is newer"), "{error}");
    assert!(!error.contains("= 4"), "{error}");
    assert!(error.contains("this build reads version 3"), "{error}");
    assert!(
        error.contains(
            "download the latest slopvac release from https://github.com/slopvac/slopvac/releases"
        ),
        "{error}"
    );
}

/// A plugin's terms win over the built-in list for an entry with the same term. The plugin lets
/// any casing of `JavaScript` pass, so `javascript`, which the built-in list alone flags, is no
/// finding, while `github`, which only the built-in list names, still is.
#[test]
fn a_plugin_term_wins_over_a_built_in_term() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "data",
        "terms = [\"terms/t.toml\"]",
        &[(
            "terms/t.toml",
            "schema_version = 3\n\n[[terms]]\nterm = \"JavaScript\"\nignore_case = true\n"
                .to_owned(),
        )],
    );
    fs::write(
        sandbox.project().join("doc.md"),
        "# Title\n\nWe write javascript on github.\n",
    )
    .unwrap();

    let (_, report, stderr) = sandbox.lint();

    assert_eq!(
        casing_fixes(&report),
        [("github".to_owned(), "GitHub".to_owned())],
        "{report}\n{stderr}"
    );
}

/// The project's terms files win over a plugin's for an entry with the same term. The plugin
/// lets any casing of `GitHub` pass, and the project declares `GitHub` with the default casing,
/// so `github` is a finding.
#[test]
fn a_project_term_wins_over_a_plugin_term() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "data",
        "terms = [\"terms/t.toml\"]",
        &[(
            "terms/t.toml",
            "schema_version = 3\n\n[[terms]]\nterm = \"GitHub\"\nignore_case = true\n".to_owned(),
        )],
    );
    let config = sandbox.project().join("slopvac.toml");
    let mut text = fs::read_to_string(&config).unwrap();
    text.push_str("\n[terms]\nfiles = [\".slopvac/terms.toml\"]\n");
    fs::write(&config, text).unwrap();
    fs::write(
        sandbox.project().join(".slopvac/terms.toml"),
        "schema_version = 3\n\n[[terms]]\nterm = \"GitHub\"\n",
    )
    .unwrap();
    fs::write(
        sandbox.project().join("doc.md"),
        "# Title\n\nWe write on github.\n",
    )
    .unwrap();

    let (_, report, stderr) = sandbox.lint();

    assert_eq!(
        casing_fixes(&report),
        [("github".to_owned(), "GitHub".to_owned())],
        "{report}\n{stderr}"
    );
}

/// Put data plugin `alpha`, whose rule `alpha:c.hit` matches [`WORD`], and data plugin `beta`,
/// which `alpha` requires and whose terms file `terms/t.toml` holds `beta_terms`, in the project.
/// Lock both, list `alpha` in the config and `beta` too when `list_beta` holds, sync them, and
/// write `doc.md`, which holds [`WORD`].
fn install_alpha_requiring_beta(sandbox: &Sandbox, list_beta: bool, beta_terms: &[u8]) {
    let alpha = sandbox.archive(
        "alpha",
        "data",
        "1.0.0",
        "categories = [\"categories/c.json\"]\n\n[[requires]]\nid = \"beta\"\nversion = \">=1\"",
        "[]",
        &[("categories/c.json", category_with("c", "hit"))],
    );
    let beta = sandbox.archive(
        "beta",
        "data",
        "1.0.0",
        "terms = [\"terms/t.toml\"]",
        "[]",
        &[("terms/t.toml", beta_terms)],
    );
    let mut config = String::from("schema_version = 3\n");
    let mut lock = String::from("schema_version = 3\n");
    for (id, digest, requires) in [("alpha", alpha, "\"beta\""), ("beta", beta, "")] {
        if id == "alpha" || list_beta {
            push_fmt(
                &mut config,
                format_args!("\n[[plugins]]\nid = \"{id}\"\nsource = \"dist/{id}.tar.gz\"\n"),
            );
        }
        push_fmt(
            &mut lock,
            format_args!(
                "\n[[plugins]]\nid = \"{id}\"\nkind = \"data\"\nversion = \"1.0.0\"\n\
                 slopvac_api = 1\nsource = \"dist/{id}.tar.gz\"\ndigest = \"{digest}\"\n\
                 requires = [{requires}]\n"
            ),
        );
    }
    fs::write(sandbox.project().join("slopvac.toml"), config).unwrap();
    fs::write(sandbox.project().join(".slopvac/plugins.lock"), lock).unwrap();
    sandbox
        .slopvac()
        .args(["--offline", "plugins", "sync"])
        .assert()
        .success();
    sandbox.trust_data();
    fs::write(
        sandbox.project().join("doc.md"),
        format!("# Title\n\nA {WORD} here.\n"),
    )
    .unwrap();
}

/// A plugin term flags the text only when the project lists the plugin. Here `beta`, which
/// provides the term, is synced and loaded as a dependency of the listed `alpha`, but the config
/// does not list it, so `zorbleflux` is no finding. Once the config lists `beta` too, it is.
#[rstest]
#[case::unlisted(false)]
#[case::listed(true)]
fn heavy_only_a_listed_plugin_s_terms_apply(#[case] list_beta: bool) {
    let sandbox = Sandbox::new();
    install_alpha_requiring_beta(
        &sandbox,
        list_beta,
        b"schema_version = 3\n\n[[terms]]\nterm = \"ZorbleFlux\"\n",
    );

    let (_, report, stderr) = sandbox.lint();

    assert!(
        rule_ids(&report).iter().any(|id| id == "alpha:c.hit"),
        "alpha did not load: {report}\n{stderr}"
    );
    let want = if list_beta {
        vec![(WORD.to_owned(), "ZorbleFlux".to_owned())]
    } else {
        Vec::new()
    };
    assert_eq!(casing_fixes(&report), want, "{report}\n{stderr}");
}

/// A terms file that is not UTF-8, in a plugin that the run loads only because a listed plugin
/// requires it, has no effect: the run does not read it, so lint does not stop on it, the
/// listed plugin's rule reports, and no term of that file applies.
#[test]
fn a_terms_file_that_is_not_utf_8_in_an_unlisted_dependency_has_no_effect() {
    let sandbox = Sandbox::new();
    install_alpha_requiring_beta(
        &sandbox,
        false,
        b"schema_version = 3\n# \xff\xfe\n\n[[terms]]\nterm = \"ZorbleFlux\"\n",
    );

    let (code, report, stderr) = sandbox.lint();

    assert_ne!(code, Some(2), "{report}\n{stderr}");
    assert!(
        rule_ids(&report).iter().any(|id| id == "alpha:c.hit"),
        "alpha did not load: {report}\n{stderr}"
    );
    assert_eq!(casing_fixes(&report), Vec::new(), "{report}\n{stderr}");
}

/// A plugin that is in the lock and the plugin store, but that the config does not list, adds
/// no term.
#[test]
fn a_synced_plugin_that_the_config_does_not_list_adds_no_term() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "data",
        "terms = [\"terms/t.toml\"]",
        &[(
            "terms/t.toml",
            "schema_version = 3\n\n[[terms]]\nterm = \"ZorbleFlux\"\n".to_owned(),
        )],
    );
    fs::write(
        sandbox.project().join("slopvac.toml"),
        "schema_version = 3\n",
    )
    .unwrap();

    let (_, report, stderr) = sandbox.lint();

    assert_eq!(casing_fixes(&report), Vec::new(), "{report}\n{stderr}");
}

/// A plugin terms file over the terms file cap of 1 MiB is refused as a project terms file
/// is: the run exits 2 with `terms-file-too-large`, names the file inside the plugin and quotes none
/// of its text.
#[test]
fn a_plugin_terms_file_over_the_cap_is_refused() {
    let sandbox = Sandbox::new();
    let cap = usize::try_from(slopvac_terms::MAX_TERMS_FILE_BYTES).unwrap();
    // Letters from a xorshift sequence, so the archive stays under the ratio that sync allows
    // an archive to expand by.
    let mut state = 0x2545_f491_4f6c_dd1d_u64;
    let filler: String = (0..cap)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            char::from(b'a' + u8::try_from(state % 26).unwrap())
        })
        .collect();
    let mut big = String::from("schema_version = 3\n# ");
    big.push_str(&filler);
    big.push_str("\n\n[[terms]]\nterm = \"ZorbleFlux\"\n");
    sandbox.install(
        "data",
        "terms = [\"terms/t.toml\"]",
        &[("terms/t.toml", big)],
    );

    let (code, report, stderr) = sandbox.lint();

    assert_eq!(code, Some(2), "{stderr}");
    assert!(
        stderr.starts_with("error[terms-file-too-large]: "),
        "{stderr}"
    );
    assert!(stderr.contains("plugin:acme/terms/t.toml"), "{stderr}");
    assert!(!stderr.contains(&filler[..64]), "{stderr}");
    assert_eq!(casing_fixes(&report), Vec::new(), "{report}");
}

/// A plugin style that names the active legacy style in `conflicts` gives one `style-conflict`
/// notice, as two ordinary conflicting styles do.
#[test]
fn heavy_a_plugin_style_that_conflicts_with_an_active_legacy_style_gives_the_notice() {
    let sandbox = acme_with(
        "styles = [\"core:legacy-normal\", \"acme:s\"]",
        &[(
            "styles/s.toml",
            "schema_version = 3\ndescription = \"S.\"\nconflicts = [\"core:legacy-normal\"]\n"
                .to_owned(),
        )],
    );
    let (_, report, stderr) = sandbox.lint();
    let found: Vec<_> = report["notices"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|n| n["code"] == "style-conflict")
        .collect();
    assert_eq!(found.len(), 1, "{report}\n{stderr}");
}

/// A PNG whose `mxfile` text chunk holds a draw.io page with one cell whose value is `label`.
fn drawio_png(label: &str) -> Vec<u8> {
    let source = format!(
        "<mxfile><diagram name=\"Page-1\"><mxGraphModel><root><mxCell id=\"c1\" value=\"{label}\" vertex=\"1\"/></root></mxGraphModel></diagram></mxfile>"
    );
    binary_run::png(Some(("tEXt", "mxfile", source.as_bytes())))
}

impl Sandbox {
    /// Install the code plugin `id` 1.0.0 with one `binary-extractor` hook `hook` that reads
    /// `formats`. It provides no file, so the run asks no trust for it, and its program is
    /// empty, so a run that started it would fail.
    fn install_extractor(&self, id: &str, hook: &str, formats: &[&str]) {
        let formats: Vec<String> = formats.iter().map(|f| format!("\"{f}\"")).collect();
        let hooks = format!(
            "[{{ kind = \"binary-extractor\", id = \"{hook}\", formats = [{}] }}]",
            formats.join(", ")
        );
        let program = format!("bin/{id}");
        let digest = self.archive(
            id,
            "code",
            "1.0.0",
            "",
            &hooks,
            &[(program.as_str(), String::new())],
        );
        self.lock_and_sync(&[(id, "code", "1.0.0", digest)]);
    }

    /// The exit code, the report and stderr of `slopvac lint --format json <name>` on a file
    /// `name` that holds `bytes`.
    fn lint_binary(&self, name: &str, bytes: &[u8]) -> (Option<i32>, Value, String) {
        let path = self.project().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        let out = self
            .slopvac()
            .args(["lint", "--format", "json", name])
            .output()
            .expect("run");
        let report = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
        (
            out.status.code(),
            report,
            String::from_utf8(out.stderr).unwrap(),
        )
    }
}

/// The report document at `path`.
fn document_at<'a>(report: &'a Value, path: &str) -> &'a Value {
    report["documents"]
        .as_array()
        .and_then(|docs| docs.iter().find(|d| d["path"] == path))
        .unwrap_or_else(|| panic!("no document {path}: {report}"))
}

/// A format that an enabled plugin hook and a built-in extractor both claim goes to no
/// extractor while the config maps it to neither: the document's one `unchecked` entry is
/// `binary-format-ambiguous`, which names both hooks and the config key, and the run exits 2.
/// The run reads the claim from the manifest alone (plugin-protocol.md section 5.5.1, host
/// row H43).
#[rstest]
#[case::a_word_document(
    "acme",
    "guide.docx",
    docx("We leverage synergy."),
    "docx",
    "`core:office`"
)]
#[case::a_plugin_named_built_in(
    "built-in",
    "guide.docx",
    docx("We leverage synergy."),
    "docx",
    "`core:office`"
)]
#[case::a_drawio_png(
    "acme",
    "chart.drawio.png",
    drawio_png("We leverage synergy."),
    "drawio-png",
    "`core:diagrams`"
)]
fn a_format_a_plugin_and_a_built_in_claim_is_unchecked_as_binary_format_ambiguous(
    #[case] plugin: &str,
    #[case] name: &str,
    #[case] bytes: Vec<u8>,
    #[case] format: &str,
    #[case] built_in: &str,
) {
    let sandbox = Sandbox::new();
    sandbox.install_extractor(plugin, "office", &[format]);

    let (code, report, stderr) = sandbox.lint_binary(name, &bytes);

    assert_eq!(code, Some(2), "{report}\n{stderr}");
    let document = document_at(&report, name);
    assert_eq!(document["findings"], json!([]), "{report}");
    let unchecked = document["unchecked"].as_array().expect("unchecked");
    assert_eq!(unchecked.len(), 1, "{report}");
    assert_eq!(unchecked[0]["code"], "binary-format-ambiguous", "{report}");
    let message = unchecked[0]["message"].as_str().expect("message");
    for named in [
        &format!("`plugin {plugin}:office`"),
        built_in,
        &format!("formats.{format}"),
    ] {
        assert!(message.contains(named), "{named} not in {message}");
    }
    assert!(!stderr.contains("plugin-"), "{stderr}");
}

/// A plugin hook that claims another format leaves the built-in extractor reading this one, so
/// the run is as without the plugin.
#[test]
fn a_plugin_claim_on_another_format_leaves_the_built_in_reading_the_file() {
    let sandbox = Sandbox::new();
    sandbox.install_extractor("acme", "slides", &["pptx"]);

    let (code, report, stderr) = sandbox.lint_binary("guide.docx", &docx("We leverage synergy."));

    let document = document_at(&report, "guide.docx");
    assert_eq!(document["unchecked"], json!([]), "{report}\n{stderr}");
    assert!(
        rule_ids(&report).iter().any(|id| id == binary_run::RULE),
        "{report}"
    );
    assert_ne!(code, Some(2), "{stderr}");
}

/// The unmapped plugin and built-in case of `binary-format-routing.json`, run through the
/// binary: no extractor gets the file, the entry names every hook and the config key, and the
/// exit is the vector's. `lint_formats_routing.rs` runs its mapped plugin-and-built-in case. Its
/// two-plugin cases name no built-in hook although the built-in extractor claims every 3.0
/// format, so they do not run here.
#[test]
fn the_unmapped_plugin_and_built_in_routing_vector_holds() {
    let vectors: Value = serde_json::from_str(include_str!(
        "../../../../schemas/v3/conformance/plugin-protocol/binary-format-routing.json"
    ))
    .unwrap();
    let case = vectors["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "plugin-and-built-in-unmapped")
        .expect("the vector case");
    let plugin_hook = case["hooks"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .find(|h| !h.starts_with("core:"))
        .expect("a plugin hook");
    let (plugin, hook) = plugin_hook.split_once(':').unwrap();
    let format = case["format"].as_str().unwrap();
    let path = case["path"].as_str().unwrap();
    let sandbox = Sandbox::new();
    sandbox.install_extractor(plugin, hook, &[format]);

    let (code, report, stderr) = sandbox.lint_binary(path, &docx("We leverage synergy."));

    assert_eq!(code.map(i64::from), case["exit"].as_i64(), "{stderr}");
    let document = document_at(&report, path);
    let codes: Vec<&Value> = document["unchecked"]
        .as_array()
        .unwrap()
        .iter()
        .map(|u| &u["code"])
        .collect();
    let expected: Vec<&Value> = case["unchecked"].as_array().unwrap().iter().collect();
    assert_eq!(codes, expected, "{report}");
    let message = document["unchecked"][0]["message"].as_str().unwrap();
    let key = case["config_key"].as_str().unwrap();
    for named in case["named_hooks"].as_array().unwrap() {
        assert!(message.contains(named.as_str().unwrap()), "{message}");
    }
    assert!(message.contains(key), "{message}");
}

/// `count` sentences of 4 bytes each.
fn sentences(count: usize) -> String {
    "Go. ".repeat(count)
}

/// The limit of the sentences budget for a document of `len` bytes (policies.md, the
/// sentences row): one sentence per 8 bytes, plus 65,536.
fn sentence_limit(len: usize) -> usize {
    len / 8 + 65_536
}

/// The `context-budget-exceeded` notices of `report`.
fn budget_notices(report: &Value) -> Vec<Value> {
    report["notices"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|n| n["code"] == "context-budget-exceeded")
        .cloned()
        .collect()
}

/// Lint `doc.md` holding `source` and assert that the run exits with `exit` and prints a valid
/// report. Exit 2 is the refusal for the sentences budget: one `context-budget-exceeded`
/// notice for `doc.md` at the limit of `source`. Any other exit reports `doc.md` and no such
/// notice.
fn assert_sentence_budget(sandbox: &Sandbox, source: &str, exit: i32) {
    fs::write(sandbox.project().join("doc.md"), source).unwrap();
    let (code, report, stderr) = sandbox.lint();
    assert_eq!(code, Some(exit), "{stderr}");
    let errors = schema_errors(&support::report_validator(), &report);
    assert!(errors.is_empty(), "{errors:?}\n{report}\n{stderr}");
    let notices = budget_notices(&report);
    if exit == 2 {
        assert_eq!(notices.len(), 1, "{report}");
        assert_eq!(notices[0]["data"]["budget"], "sentences", "{report}");
        assert_eq!(notices[0]["data"]["path"], "doc.md", "{report}");
        assert_eq!(
            notices[0]["data"]["limit"],
            sentence_limit(source.len()),
            "{report}"
        );
        assert!(
            stderr.contains("error[context-budget-exceeded]"),
            "{stderr}"
        );
    } else {
        assert_eq!(notices, Vec::<Value>::new(), "{report}");
        let paths: Vec<&Value> = report["documents"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|d| &d["path"])
            .collect();
        assert_eq!(paths, [&json!("doc.md")], "{report}");
    }
}

/// The prose split and the split of a code block that a plugin tagger reads draw on one
/// sentence count (policies.md, the sentences row). A paragraph and a code block of 70000
/// sentences each make a document of about 560,000 bytes, whose limit is about 135,500. The
/// paragraph fits it, and so does the block, which the tagger alone reads without the
/// paragraph. Together they are 140000 and are refused.
#[rstest]
#[case::prose_and_a_tagged_code_block(true, true, 2)]
#[case::prose_and_an_untagged_code_block(false, true, 0)]
fn nightly_a_code_block_a_plugin_tagger_reads_draws_on_the_count_of_the_prose(
    #[case] with_tagger: bool,
    #[case] with_prose: bool,
    #[case] exit: i32,
) {
    const COUNT: usize = 70_000;
    let sandbox = Sandbox::new();
    let mut files = vec![("categories/c.json", category())];
    let mut provides = "categories = [\"categories/c.json\"]".to_owned();
    if with_tagger {
        provides.push_str("\ntaggers = [\"taggers/t.yaml\"]");
        files.push((
            "taggers/t.yaml",
            "schema_version: 3\nid: acme-c\ntag: acme-k\nscope: sentence\nwhen:\n  \
             block_kind: code-block\n  sentence: 'zzz'\n"
                .to_owned(),
        ));
    }
    sandbox.install("data", &provides, &files);
    let prose = if with_prose {
        format!("{}\n\n", sentences(COUNT))
    } else {
        String::new()
    };
    let source = format!("{prose}```\n{}\n```\n", sentences(COUNT));
    let limit =
        sentence_limit(format!("{}\n\n```\n{}\n```\n", sentences(COUNT), sentences(COUNT)).len());
    assert!(
        (COUNT..2 * COUNT).contains(&limit),
        "each split fits alone, not both"
    );

    assert_sentence_budget(&sandbox, &source, exit);
}

// The cases of `nightly_a_code_block_a_plugin_tagger_reads_draws_on_the_count_of_the_prose` that run in the pull request lane.
#[rstest]
#[case::a_tagged_code_block_alone(true, false, 0)]
fn a_code_block_a_plugin_tagger_reads_draws_on_the_count_of_the_prose(
    #[case] with_tagger: bool,
    #[case] with_prose: bool,
    #[case] exit: i32,
) {
    nightly_a_code_block_a_plugin_tagger_reads_draws_on_the_count_of_the_prose(
        with_tagger,
        with_prose,
        exit,
    );
}

/// The prose split, table cells included, and the composite text that a plugin lexical rule
/// of document scope reads draw on one sentence count (policies.md, the sentences and
/// table-cells rows). The prose split charges all but the first sentence of each cell, and the
/// composite text reads the sentences the prose split already holds and builds none. A
/// paragraph of 70000 sentences and two table cells of 35000 make a document of about 560,000
/// bytes, whose limit is 135,538. The prose split holds 70000 and leaves 65,538. Each cell's
/// split of 35000 fits in that alone, so a split that checked the count without charging it
/// would pass; both together charge 69,998, and the run is refused. A fenced code block that
/// no tagger reads adds 40,000 bytes and no sentence, which lifts the limit to 140,539, just
/// above the 139,998, and the run passes. A composite that charged the cells again holds
/// 209,996 and fails that case.
#[rstest]
#[case::a_document_rule(true, false, 2)]
#[case::a_document_rule_with_padding(true, true, 0)]
#[case::a_sentence_rule(false, false, 2)]
#[case::a_sentence_rule_with_padding(false, true, 0)]
fn nightly_table_cells_and_the_composite_text_draw_on_the_count_of_the_prose(
    #[case] document_scope: bool,
    #[case] padded: bool,
    #[case] exit: i32,
) {
    const COUNT: usize = 70_000;
    let scope = if document_scope {
        r#","scope":"document""#
    } else {
        ""
    };
    let rule = format!(
        r#"{{"id":"doc","name":"N","message":"Found {{match}}.","severity":"warning","match":{{"kind":"tokens","tokens":["{WORD}"]}}{scope},"citation":{{"source":"s"}}}}"#
    );
    let sandbox = Sandbox::new();
    sandbox.install(
        "data",
        "categories = [\"categories/c.json\"]",
        &[("categories/c.json", category_with_rules("c", &rule))],
    );
    let cell = sentences(COUNT / 2);
    let prose = format!(
        "{}\n\n| h |\n|---|\n| {cell}|\n| {cell}|\n",
        sentences(COUNT)
    );
    let padding = format!("\n```\n{}```\n", "abcdefg\n".repeat(5_000));
    let left = sentence_limit(prose.len()) - COUNT;
    assert!(
        (COUNT / 2..=COUNT).contains(&left),
        "each cell fits what the prose leaves, not both"
    );
    let padded_limit = sentence_limit(prose.len() + padding.len());
    assert!(
        (2 * COUNT..2 * COUNT + 1_000).contains(&padded_limit),
        "the padding lifts the limit just above both"
    );
    let source = if padded { prose + &padding } else { prose };

    assert_sentence_budget(&sandbox, &source, exit);
}

/// A rule pattern's `allowed-words` placeholder takes the document's `terms.allow` list
/// (rules.md, "PCRE2 patterns"; config.md, section 1.2), for a plugin rule and for the core
/// `title-case-heading` rule alike. Two documents of one run with other lists get other results:
/// an `[[overrides]]` block's list replaces the project's. A list of two words stays one group in
/// the pattern, so neither word matches alone.
/// PR-justified: a plugin sync and trust, then one lint run. Only a plugin rule can carry a
/// placeholder other than the core's, so the test must install one.
#[test]
fn a_placeholder_takes_the_allow_list_of_each_document() {
    let place = r#"{"schema_version":3,"id":"c","title":"T","description":"D","rules":[{"id":"place","name":"N","message":"Found {match}.","severity":"warning","match":{"kind":"pattern","pattern":"\\bALLOWED blorpet\\b","placeholders":{"ALLOWED":"allowed-words"}},"citation":{"source":"s"}}]}"#;
    let sandbox = Sandbox::new();
    sandbox.install_dir(&[("categories/c.json", place.to_owned())]);
    let config = sandbox.project().join("slopvac.toml");
    let mut text = fs::read_to_string(&config).unwrap();
    text.push_str(
        "\n[terms]\nallow = [\"Acme\", \"Other\"]\n\n[[overrides]]\nfiles = [\"b.md\"]\n\n\
         [overrides.terms]\nallow = [\"Other\"]\n",
    );
    fs::write(&config, text).unwrap();
    let body = "# Install Acme\n\nAcme blorpet here. Other blorpet there. Acme and Other alone.\n";
    fs::write(sandbox.project().join("doc.md"), body).unwrap();
    fs::write(sandbox.project().join("b.md"), body).unwrap();

    let (code, report, stderr) = sandbox.lint_with_args(&["b.md"]);

    assert_ne!(code, Some(2), "{stderr}");
    let hits: Vec<(String, String, String, u64)> = report["documents"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|d| {
            let path = d["path"].as_str().unwrap_or_default().to_owned();
            d["findings"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(move |f| {
                    let id = f["rule_id"].as_str()?;
                    (id == "acme:c.place" || id == "core:ai-tells-formatting.title-case-heading")
                        .then(|| {
                            let text = f["matched_text"].as_str().unwrap_or_default();
                            let column = f["column"].as_u64().unwrap_or_default();
                            (path.clone(), id.to_owned(), text.to_owned(), column)
                        })
                })
        })
        .collect();
    let hit = |path: &str, id: &str, text: &str, column: u64| {
        (path.to_owned(), id.to_owned(), text.to_owned(), column)
    };
    let mut hits = hits;
    hits.sort();
    assert_eq!(
        hits,
        [
            hit("b.md", "acme:c.place", "Other blorpet", 20),
            hit(
                "b.md",
                "core:ai-tells-formatting.title-case-heading",
                "Install Acme",
                3
            ),
            hit("doc.md", "acme:c.place", "Acme blorpet", 1),
            hit("doc.md", "acme:c.place", "Other blorpet", 20),
        ],
        "{report}"
    );
}

/// A plugin genre's `styles` apply in the genre layer, in order, between the genres it extends and
/// its own settings (config.md, sections 1.1 and 1.3.1). A core style that turns the genre layer
/// off turns them off too, and a style the config lists still applies.
/// PR-justified: a plugin sync and trust, then two lint runs. Only a plugin genre can list a
/// plugin style, so the test must install one.
#[test]
fn a_plugin_genre_applies_its_styles_between_its_parents_and_its_own_settings() {
    let rule = |id: &str, word: &str| {
        format!(
            r#"{{"id":"{id}","name":"N","message":"Found {{match}}.","severity":"warning","match":{{"kind":"tokens","tokens":["{word}"]}},"citation":{{"source":"s"}}}}"#
        )
    };
    let category = format!(
        r#"{{"schema_version":3,"id":"c","title":"T","description":"D","rules":[{},{},{}]}}"#,
        rule("x", "xorp"),
        rule("y", "yorp"),
        rule("z", "zorp")
    );
    let sandbox = Sandbox::new();
    sandbox.install_dir_with(
        "categories = [\"categories/c.json\"]\ngenres = [\"genres/*.yaml\"]\n\
         styles = [\"styles/*.toml\"]",
        &[
            ("categories/c.json", category),
            (
                "genres/base.yaml",
                "schema_version: 3\nid: base\nrules: {c.z: suggestion}\n".to_owned(),
            ),
            (
                "genres/memo.yaml",
                "schema_version: 3\nid: memo\nextends: [base]\nstyles: [s1, s2]\n\
                 rules: {c.x: warning}\n"
                    .to_owned(),
            ),
            (
                "styles/s1.toml",
                "schema_version = 3\n[rules]\n\"c.x\" = \"error\"\n\"c.y\" = \"error\"\n\
                 \"c.z\" = \"error\"\n"
                    .to_owned(),
            ),
            (
                "styles/s2.toml",
                "schema_version = 3\n[rules]\n\"c.y\" = \"suggestion\"\n".to_owned(),
            ),
        ],
    );
    let config = sandbox.project().join("slopvac.toml");
    let listed = fs::read_to_string(&config).unwrap();
    let genre = "\n[[genres]]\ngenre = \"acme:memo\"\nfiles = [\"doc.md\"]\n";
    fs::write(&config, format!("{listed}{genre}")).unwrap();
    fs::write(
        sandbox.project().join("doc.md"),
        "We xorp, yorp and zorp.\n",
    )
    .unwrap();
    let levels = || {
        let (code, report, stderr) = sandbox.lint();
        assert_ne!(code, Some(2), "{stderr}");
        let mut out: Vec<(String, String)> = report["documents"][0]["findings"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|f| f["plugin"] == "acme")
            .map(|f| {
                let id = f["rule_id"].as_str().unwrap_or_default().to_owned();
                (id, f["severity"].as_str().unwrap_or_default().to_owned())
            })
            .collect();
        out.sort();
        out
    };
    let level = |id: &str, severity: &str| (format!("acme:c.{id}"), severity.to_owned());

    let by_genre = levels();
    // A core style turns the genre layer off; the style the config lists still applies.
    let off = "styles = [\"core:legacy-normal\", \"acme:s2\"]\n";
    fs::write(&config, format!("{off}{listed}{genre}")).unwrap();
    let layer_off = levels();

    assert_eq!(
        by_genre,
        [
            level("x", "warning"),
            level("y", "suggestion"),
            level("z", "error")
        ]
    );
    assert_eq!(
        layer_off,
        [
            level("x", "warning"),
            level("y", "suggestion"),
            level("z", "warning")
        ]
    );
}

/// The trust key of a data plugin read in place (plugins.md, section 8).
mod in_place_trust;

mod compat {
    mod preserve {
        use super::super::*;

        /// A rule whose `applies_to.genres` leaves out the requested genre is dropped from
        /// `rules --genre`, and `--include-excluded` lists it again.
        /// PR-justified: a plugin sync and trust, then two `rules` runs. Only a plugin rule can
        /// carry `applies_to.genres`, so the test must install one.
        /// Compat: opt:rules:--include-excluded
        #[test]
        fn include_excluded_keeps_a_rule_that_its_applies_to_leaves_out() {
            let category = recommended_for_category(&["consumer", "how-to"]).replacen(
                r#""severity":"warning","#,
                r#""severity":"warning","applies_to":{"genres":["consumer"]},"#,
                1,
            );
            let sandbox = acme_with(
                "",
                &[
                    ("categories/c.json", category),
                    ("genres/g.yaml", "schema_version: 3\nid: g\n".to_owned()),
                ],
            );
            let how_to = snap_rule_ids(&sandbox, &["--genre", "how-to"]);
            let included = snap_rule_ids(&sandbox, &["--genre", "how-to", "--include-excluded"]);
            assert!(!how_to.iter().any(|id| id == "acme:c.hit"), "{how_to:?}");
            assert!(included.iter().any(|id| id == "acme:c.hit"), "{included:?}");
            assert!(how_to.iter().all(|id| included.contains(id)));
        }
    }
}
