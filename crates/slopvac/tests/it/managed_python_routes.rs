//! A managed-Python code plugin whose tree, as it is now, has no environment that `plugins sync`
//! built, on every route that starts a code plugin (plugins.md, section 8; plugin-protocol.md,
//! section 10). The trust hash of a managed launch covers the environment, so no trust covers
//! such a launch, and the run refuses it with `plugin-untrusted`, exit 2, before anything spawns.
//! That is the state of a plugin directory edited after `plugins sync` and `plugins trust`: the
//! environment is keyed by the tree it was built for.
//!
//! The lock is written by hand, so no uv builds an environment, and the plugin lists no data
//! files, so the synced-plugin load does not refuse it first and the route's own preflight
//! answers.
#![cfg(unix)]
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

use rstest::rstest;
use serde_json::Value;
use snapbox::cmd::{Command, cargo_bin};

/// How a route reports its refusal: the root notices of a JSON lint report, or only the
/// diagnostic on standard error, for a command with no JSON error output.
#[derive(Clone, Copy)]
enum Shows {
    Report,
    Stderr,
}

/// A project with the managed-Python plugin `acme` as the directory `plugins/acme`, listed and
/// locked by its path, with per-user directories of its own below the same temporary root.
struct Project {
    root: tempfile::TempDir,
}

impl Project {
    /// The plugin declares `hook`, and the config ends with `routes`.
    fn new(hook: &str, routes: &str) -> Self {
        let project = Self {
            root: tempfile::tempdir().unwrap(),
        };
        let dir = project.dir();
        let plugin = dir.join("plugins/acme");
        fs::create_dir_all(&plugin).unwrap();
        fs::create_dir_all(dir.join(".slopvac")).unwrap();
        fs::write(
            plugin.join("slopvac-plugin.toml"),
            format!(
                "schema_version = 3\nid = \"acme\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
                 kind = \"code\"\n\n[plugin]\nruntime = \"python\"\npython = \"3.12\"\n\
                 command = \"plugin.py\"\nnetwork = false\nhooks = [{hook}]\n\
                 features = {{ required = [], optional = [] }}\n"
            ),
        )
        .unwrap();
        fs::write(plugin.join("plugin.py"), "raise SystemExit(3)\n").unwrap();
        fs::write(
            dir.join("slopvac.toml"),
            format!(
                "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nsource = \"plugins/acme\"\n\n\
                 {routes}\n"
            ),
        )
        .unwrap();
        fs::write(
            dir.join(".slopvac/plugins.lock"),
            "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nkind = \"code\"\n\
             version = \"1.0.0\"\nslopvac_api = 1\nsource = \"plugins/acme\"\n",
        )
        .unwrap();
        for name in ["a.md", "old.md", "f.md", "a.vac"] {
            fs::write(dir.join(name), "# Title\n\nA plain sentence here.\n").unwrap();
        }
        fs::write(dir.join("a.docx"), b"PK\x03\x04").unwrap();
        project
    }

    /// Every file below the project with its bytes, by relative path.
    fn files(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
            for entry in fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if entry.file_type().unwrap().is_dir() {
                    walk(root, &path, out);
                } else {
                    let rel = path.strip_prefix(root).unwrap().to_path_buf();
                    out.insert(rel, fs::read(&path).unwrap());
                }
            }
        }
        let mut out = BTreeMap::new();
        walk(&self.dir(), &self.dir(), &mut out);
        out
    }

    fn dir(&self) -> PathBuf {
        self.root.path().join("project")
    }

    /// `HOME` and the XDG directories of every run, each below the temporary root.
    fn user_dirs(&self) -> [(&'static str, PathBuf); 5] {
        let home = self.root.path().join("home");
        let dirs = [
            ("HOME", home.clone()),
            ("XDG_CACHE_HOME", home.join("cache")),
            ("XDG_CONFIG_HOME", home.join("config")),
            ("XDG_DATA_HOME", home.join("data")),
            ("XDG_STATE_HOME", home.join("state")),
        ];
        for (name, path) in &dirs {
            assert!(
                path.starts_with(self.root.path()),
                "{name} is outside the test's root: {}",
                path.display()
            );
        }
        dirs
    }

    /// The binary in the project with `args`, and `--offline` first when `offline`.
    fn slopvac(&self, offline: bool, args: &[&str]) -> Output {
        let mut cmd = Command::new(cargo_bin!("slopvac"))
            .current_dir(self.dir())
            .env("SLOPVAC_NO_UPDATE_CHECK", "1")
            .env("NO_COLOR", "1");
        for (name, path) in self.user_dirs() {
            cmd = cmd.env(name, path);
        }
        for var in [
            "SLOPVAC_OFFLINE",
            "SLOPVAC_LOG",
            "SLOPVAC_CACHE_DIR",
            "SLOPVAC_TRUST",
            "CI",
            "FORCE_COLOR",
            "CLICOLOR_FORCE",
        ] {
            cmd = cmd.env_remove(var);
        }
        if offline {
            cmd = cmd.arg("--offline");
        }
        cmd.args(args).output().unwrap()
    }
}

/// The codes of the `error[...]` diagnostics on standard error.
fn stderr_codes(stderr: &str) -> Vec<&str> {
    stderr
        .lines()
        .filter_map(|l| l.strip_prefix("error[")?.split_once(']').map(|(c, _)| c))
        .collect()
}

/// The codes of the root notices of a JSON lint report.
fn notice_codes(stdout: &[u8]) -> Vec<String> {
    let report: Value = serde_json::from_slice(stdout).expect("a JSON report");
    report["notices"]
        .as_array()
        .expect("notices")
        .iter()
        .map(|n| n["code"].as_str().expect("a notice code").to_owned())
        .collect()
}

/// One route of each command that starts a code plugin: a `lint` document hook, a `lint`
/// reporter, a `review` provider and a `setup` recipe.
#[rstest]
#[case::tagger(
    r#"{ kind = "tagger", id = "h", tags = ["qa"] }"#,
    "[hooks]\ntaggers = [\"acme:h\"]",
    &["lint", "--json", "a.md"],
    Shows::Report
)]
#[case::reporter(
    r#"{ kind = "reporter", id = "h" }"#,
    "[hooks]\nreporters = [\"acme:h\"]",
    &["lint", "--format", "plugin:acme:h", "a.md"],
    Shows::Stderr
)]
#[case::provider(
    r#"{ kind = "provider", id = "h" }"#,
    "[review]\nprovider = \"acme\"\nmodel = \"tester\"",
    &["review", "a.md", "--original", "old.md", "--type", "rewrite", "--scope-approved", "--reviewer-model", "tester"],
    Shows::Stderr
)]
#[case::recipe(
    r#"{ kind = "recipe", id = "h", harnesses = ["zed"] }"#,
    "[hooks]\nrecipes = [\"acme:h\"]",
    &["setup", "acme:zed", "--format", "json"],
    Shows::Stderr
)]
fn a_managed_python_plugin_with_no_environment_for_its_tree_is_untrusted_on_each_command(
    #[case] hook: &str,
    #[case] routes: &str,
    #[case] args: &[&str],
    #[case] shows: Shows,
) {
    assert_refused(hook, routes, args, shows);
}

/// The other document routes, which reach the plugin through the same route preflight as the
/// tagger above, so the pull-request tier runs only the tagger.
#[rstest]
#[case::scorer(
    r#"{ kind = "scorer", id = "h" }"#,
    "[[hooks.scorers]]\nhook = \"acme:h\"",
    &["lint", "--json", "a.md"],
    Shows::Report
)]
#[case::fixer(
    r#"{ kind = "fixer", id = "h" }"#,
    "[[hooks.fixers]]\nhook = \"acme:h\"\nrules = [\"core:orwell.unsupported-evaluative\"]",
    &["lint", "--fix", "--json", "f.md"],
    Shows::Report
)]
#[case::extractor(
    r#"{ kind = "extractor", id = "h", suffixes = [".vac"] }"#,
    "[hooks.extractors]\n\".vac\" = \"acme:h\"",
    &["lint", "--json", "a.vac"],
    Shows::Report
)]
#[case::binary_extractor(
    r#"{ kind = "binary-extractor", id = "h", formats = ["docx"] }"#,
    "[formats]\ndocx = \"acme:h\"",
    &["lint", "--json", "a.docx"],
    Shows::Report
)]
fn nightly_a_managed_python_plugin_with_no_environment_for_its_tree_is_untrusted_on_every_document_route(
    #[case] hook: &str,
    #[case] routes: &str,
    #[case] args: &[&str],
    #[case] shows: Shows,
) {
    assert_refused(hook, routes, args, shows);
}

/// The run of `args` in a project whose plugin declares `hook` and whose config routes it with
/// `routes` exits 2 with `plugin-untrusted` alone and writes nothing to the project.
fn assert_refused(hook: &str, routes: &str, args: &[&str], shows: Shows) {
    let project = Project::new(hook, routes);
    // `review` needs the network; every other route runs offline.
    let offline = args[0] != "review";

    let before = project.files();

    let out = project.slopvac(offline, args);

    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert_eq!(stderr_codes(&stderr), ["plugin-untrusted"], "{stderr}");
    if let Shows::Report = shows {
        assert_eq!(notice_codes(&out.stdout), ["plugin-untrusted"], "{stderr}");
    }
    assert_eq!(
        project.files(),
        before,
        "a refused run wrote to the project"
    );
}
