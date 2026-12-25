//! A tree of projects whose configs list data plugins used in place, for the per-file plugin
//! tests (per-file config design, section 8.1). Each plugin is locked by its tree hash and
//! trusted through `SLOPVAC_TRUST`, as CI trusts a data plugin, so no setup command runs.
#![allow(
    dead_code,
    reason = "not every test binary that declares `mod support;` uses the plugin tree"
)]
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use slopvac_fs::fork_fence::FencedCommand as _;
use std::cell::RefCell;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

use serde_json::Value;

/// One data plugin to write: its id, version, the word its one rule `c.r0` matches, and the
/// plugins it requires.
pub(crate) struct Plugin<'a> {
    pub(crate) id: &'a str,
    pub(crate) version: &'a str,
    pub(crate) word: &'a str,
    pub(crate) requires: &'a [&'a str],
    /// More `[provides]` lines, and the files they name.
    pub(crate) provides: &'a str,
    pub(crate) files: &'a [(&'a str, &'a str)],
}

impl<'a> Plugin<'a> {
    /// Plugin `id` 1.0.0 whose rule matches `word`.
    pub(crate) const fn new(id: &'a str, word: &'a str) -> Self {
        Self {
            id,
            version: "1.0.0",
            word,
            requires: &[],
            provides: "",
            files: &[],
        }
    }
}

/// A temporary tree, with per-user directories of its own under `home/`.
pub(crate) struct Tree {
    dir: tempfile::TempDir,
    /// The trust hash of each plugin written, which `SLOPVAC_TRUST` names.
    trust: RefCell<Vec<String>>,
}

/// What a command returned.
pub(crate) struct Run {
    pub(crate) code: Option<i32>,
    /// The parsed standard output; `Null` when it holds no JSON.
    pub(crate) report: Value,
    /// Standard output and standard error, in that order.
    pub(crate) text: String,
    pub(crate) stderr: String,
}

impl Tree {
    pub(crate) fn new() -> Self {
        let tree = Self {
            dir: tempfile::tempdir().unwrap(),
            trust: RefCell::new(Vec::new()),
        };
        fs::create_dir_all(tree.path("home")).unwrap();
        tree
    }

    /// `rel` under the tree.
    pub(crate) fn path(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }

    /// Write `text` at `rel`, with its directories.
    pub(crate) fn write(&self, rel: &str, text: &str) {
        let path = self.path(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// Write `plugin` at `dir` and return its tree hash. When `trusted`, `SLOPVAC_TRUST` names it.
    pub(crate) fn plugin(&self, dir: &str, plugin: &Plugin<'_>, trusted: bool) -> String {
        let Plugin {
            id,
            version,
            word,
            requires,
            provides,
            files,
        } = plugin;
        let mut needs = String::new();
        for r in *requires {
            write!(needs, "\n[[requires]]\nid = \"{r}\"\nversion = \">=1\"\n").unwrap();
        }
        self.write(
            &format!("{dir}/slopvac-plugin.toml"),
            &format!(
                "schema_version = 3\nid = \"{id}\"\nversion = \"{version}\"\nslopvac_api = 1\n\
                 kind = \"data\"\n\n[provides]\ncategories = [\"categories/c.json\"]\n\
                 {provides}\n{needs}"
            ),
        );
        self.write(
            &format!("{dir}/categories/c.json"),
            &format!(
                r#"{{"schema_version":3,"id":"c","title":"T","description":"D","rules":[{{"id":"r0","name":"N","message":"{id} {version}","match":{{"kind":"pattern","pattern":"{word}"}},"citation":{{"source":"s"}}}}]}}"#
            ),
        );
        for (name, text) in *files {
            self.write(&format!("{dir}/{name}"), text);
        }
        let digest = slopvac_plugins::extract::tree_hash_as(
            &self.path(dir),
            slopvac_plugins::extract::ExecSource::Modes,
        )
        .unwrap()
        .to_string();
        // `SLOPVAC_TRUST` names a plugin read in place by its id and its path text, the
        // `plugins/<id>` source that every caller locks (policies.md, section 1.6).
        if trusted {
            let stand_in = slopvac_plugins::lock::Digest::of_path_source(&format!("plugins/{id}"));
            self.trust
                .borrow_mut()
                .push(slopvac_plugins::trust::data_trust_hash(id, stand_in.as_str()).to_string());
        }
        digest
    }

    /// Give project `project` a config that lists `listed`, after the top-level lines `head`,
    /// and a lock that pins every plugin of `plugins`, each in place under
    /// `<project>/plugins/<id>`. When `trusted`, each plugin is trusted.
    pub(crate) fn project(
        &self,
        project: &str,
        head: &str,
        listed: &[&str],
        plugins: &[Plugin<'_>],
        trusted: bool,
    ) {
        let mut config = format!("schema_version = 3\n{head}\n");
        for id in listed {
            write!(
                config,
                "\n[[plugins]]\nid = \"{id}\"\nsource = \"plugins/{id}\"\n"
            )
            .unwrap();
        }
        let mut lock = String::from("schema_version = 3\n");
        for plugin in plugins {
            let id = plugin.id;
            let digest = self.plugin(&format!("{project}/plugins/{id}"), plugin, trusted);
            let requires: Vec<String> =
                plugin.requires.iter().map(|r| format!("\"{r}\"")).collect();
            write!(
                lock,
                "\n[[plugins]]\nid = \"{id}\"\nkind = \"data\"\nversion = \"{}\"\n\
                 slopvac_api = 1\nsource = \"plugins/{id}\"\ndigest = \"{digest}\"\n\
                 requires = [{}]\n",
                plugin.version,
                requires.join(", ")
            )
            .unwrap();
        }
        self.write(&format!("{project}/slopvac.toml"), &config);
        self.write(&format!("{project}/.slopvac/plugins.lock"), &lock);
    }

    /// Project `project` listing the one trusted plugin `id`, whose rule matches `word`.
    pub(crate) fn data_project(&self, project: &str, id: &str, word: &str) {
        self.project(project, "", &[id], &[Plugin::new(id, word)], true);
    }

    /// The installed binary in `cwd` (relative to the tree), with the tree's per-user
    /// directories and every trusted plugin in `SLOPVAC_TRUST`.
    pub(crate) fn slopvac(&self, cwd: &str) -> Command {
        let home = self.path("home");
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_slopvac"));
        cmd.current_dir(self.path(cwd))
            .env("SLOPVAC_NO_UPDATE_CHECK", "1")
            .env("HOME", &home)
            .env("XDG_CACHE_HOME", home.join("cache"))
            .env("XDG_CONFIG_HOME", home.join("config"))
            .env("XDG_DATA_HOME", home.join("data"))
            .env("XDG_STATE_HOME", home.join("state"))
            .env("NO_COLOR", "1")
            .env("SLOPVAC_TRUST", self.trust.borrow().join(","));
        for var in [
            "SLOPVAC_OFFLINE",
            "SLOPVAC_LOG",
            "SLOPVAC_CACHE_DIR",
            "CI",
            "FORCE_COLOR",
            "CLICOLOR_FORCE",
        ] {
            cmd.env_remove(var);
        }
        cmd
    }

    /// `slopvac <args>` in `cwd`.
    pub(crate) fn run(&self, cwd: &str, args: &[&str]) -> Run {
        let out = self.slopvac(cwd).args(args).output_fenced().unwrap();
        Run {
            code: out.status.code(),
            report: serde_json::from_slice(&out.stdout).unwrap_or(Value::Null),
            text: format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    }

    /// `slopvac lint --format json <operands>` in `cwd`.
    pub(crate) fn lint(&self, cwd: &str, operands: &[&str]) -> Run {
        self.run(cwd, &[&["lint", "--format", "json"][..], operands].concat())
    }

    /// The canonical path of `rel`.
    pub(crate) fn canonical(&self, rel: &str) -> PathBuf {
        fs::canonicalize(self.path(rel)).unwrap()
    }
}

impl Run {
    /// The document of the report shown as `path`.
    pub(crate) fn doc(&self, path: &str) -> &Value {
        self.report["documents"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|d| d["path"] == path)
            .unwrap_or_else(|| panic!("no document {path} in {}", self.report))
    }

    /// `(rule_id, message)` of each finding of the document `path`.
    pub(crate) fn findings(&self, path: &str) -> Vec<(String, String)> {
        self.doc(path)["findings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| {
                (
                    f["rule_id"].as_str().unwrap().to_owned(),
                    f["message"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    }

    /// The plugin findings of `path`: those whose rule id is not a core one.
    pub(crate) fn plugin_findings(&self, path: &str) -> Vec<(String, String)> {
        self.findings(path)
            .into_iter()
            .filter(|(rule, _)| !rule.starts_with("core:"))
            .collect()
    }

    /// Whether the report has a document shown as `path`.
    pub(crate) fn has_doc(&self, path: &str) -> bool {
        self.report["documents"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|d| d["path"] == path)
    }

    /// `(code, path)` of each report notice, the path empty when it has none.
    pub(crate) fn notices(&self) -> Vec<(String, String)> {
        self.report["notices"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|n| {
                (
                    n["code"].as_str().unwrap_or_default().to_owned(),
                    n["path"].as_str().unwrap_or_default().to_owned(),
                )
            })
            .collect()
    }

    /// The codes of the report notices.
    pub(crate) fn codes(&self) -> Vec<String> {
        self.notices().into_iter().map(|(code, _)| code).collect()
    }
}
