//! The lock that the checked catalogue load of a `lint` run read is the lock that its routes are
//! checked against (config.md, section 1.3.5). A `plugins sync` that commits another lock after
//! that load and before the route preflight does not move the run to the plugin the new lock
//! pins: the start compares the entry the run checked with the lock on disk and refuses.
//!
//! The load, the preflight and the start are the production ones of `lint`, run in-process
//! because the moment between the load and the preflight runs no plugin code that a test could
//! time. Only the per-user directories and that moment come from the test. A unit test process
//! is no plugin launcher, so a start that passes every check ends at the launch with
//! `launcher-not-installed` and spawns nothing: that code is how a case sees that the run went
//! on to launch a plugin, and a refusal before it is how a case sees that nothing would start.
//!
//! PR-justified: each case builds the core catalogue and syncs and trusts two code plugins
//! through the production `plugins` commands; a PR that touches the catalogue-to-preflight
//! handoff must catch a regression before merge.

use std::cell::Cell;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use super::test_seam;
use crate::engine::{EngineLinter, LintRequest, Linter as _, RunOutcome};
use crate::env::MapEnv;

/// A project whose root config lists the code plugin `acme` and routes `.adoc` files to its
/// extractor `adoc`. Version A of `acme` is at `plugins/acme`, version B, with another tree, at
/// `plugins/acme-b`; both are synced and trusted, and the lock on disk pins A. The input is
/// `a.adoc`, beside the named directory `sub/`, whose config extends `sub/shared.toml`.
struct Project {
    dir: tempfile::TempDir,
    /// The lock that pins A, as `plugins sync` wrote it.
    lock_a: String,
    /// The lock that pins B, as `plugins sync` wrote it.
    lock_b: String,
}

impl Project {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut project = Self {
            dir,
            lock_a: String::new(),
            lock_b: String::new(),
        };
        let root = project.root();
        fs::create_dir_all(root.join(".slopvac")).unwrap();
        project.plugin("acme", "a");
        project.plugin("acme-b", "b");
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::write(
            root.join("sub/slopvac.toml"),
            "schema_version = 3\nextends = [\"shared.toml\"]\n",
        )
        .unwrap();
        fs::write(
            root.join("sub/shared.toml"),
            "schema_version = 3\n[rules]\n\"core:nope.shared\" = \"off\"\n",
        )
        .unwrap();
        fs::write(root.join("a.adoc"), "= T\n\nIt is robust.\n").unwrap();
        // B first, so the lock left on disk pins A.
        project.lock_b = project.sync_and_trust("plugins/acme-b");
        project.lock_a = project.sync_and_trust("plugins/acme");
        assert_ne!(project.lock_a, project.lock_b);
        project
    }

    fn root(&self) -> PathBuf {
        self.dir.path().join("project")
    }

    fn lock_path(&self) -> PathBuf {
        self.root().join(".slopvac/plugins.lock")
    }

    /// Version `version` of `acme` at `plugins/<dir>`: an extractor `adoc` whose script names
    /// the version, so each version has a tree of its own.
    fn plugin(&self, dir: &str, version: &str) {
        let plugin = self.root().join("plugins").join(dir);
        fs::create_dir_all(plugin.join("bin")).unwrap();
        fs::write(
            plugin.join("slopvac-plugin.toml"),
            "schema_version = 3\nid = \"acme\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             kind = \"code\"\n[provides]\n[plugin]\ncommand = \"bin/plugin\"\n\
             args = []\nnetwork = false\n\
             hooks = [{ kind = \"extractor\", id = \"adoc\", suffixes = [\".adoc\"] }]\n\
             features = { required = [], optional = [] }\n",
        )
        .unwrap();
        let script = plugin.join("bin/plugin");
        fs::write(
            &script,
            ["#!/bin/sh\n# version ", version, "\nexit 0\n"].concat(),
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(plugin.join(".slopvac-exec"), "bin/plugin\n").unwrap();
    }

    /// The root config with `acme` from `source`.
    fn config(&self, source: &str) {
        fs::write(
            self.root().join("slopvac.toml"),
            format!(
                "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nsource = \"{source}\"\n\n\
                 [hooks.extractors]\n\".adoc\" = \"acme:adoc\"\n"
            ),
        )
        .unwrap();
    }

    /// Point the root config and the lock at `source`, the lock pinning the tree there, then
    /// sync and trust `acme` as a user would, and return that lock.
    fn sync_and_trust(&self, source: &str) -> String {
        self.config(source);
        let digest = slopvac_plugins::extract::tree_hash_as(
            &self.root().join(source),
            slopvac_plugins::extract::ExecSource::Modes,
        )
        .unwrap();
        write_lock(
            &self.lock_path(),
            &format!(
                "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nkind = \"code\"\n\
                 version = \"1.0.0\"\nslopvac_api = 1\nsource = \"{source}\"\n\
                 digest = \"{digest}\"\n"
            ),
        );
        let env = self.env();
        let root = self.root();
        assert_eq!(crate::run::plugins_in_dir(&["sync"], &env, &root), 0);
        assert_eq!(
            crate::run::plugins_in_dir(&["trust", "acme"], &env, &root),
            0
        );
        fs::read_to_string(self.lock_path()).unwrap()
    }

    fn env(&self) -> MapEnv {
        let home = self.dir.path().join("home");
        let at = |rel: &str| home.join(rel).display().to_string();
        MapEnv::new(
            &[
                ("HOME", &at("")),
                ("XDG_CACHE_HOME", &at("cache")),
                ("XDG_CONFIG_HOME", &at("config")),
                ("XDG_DATA_HOME", &at("data")),
                ("XDG_STATE_HOME", &at("state")),
            ],
            false,
        )
    }

    /// `lint a.adoc sub/` in-process, with `after_load` run once after the checked load.
    fn lint(&self, after_load: impl FnOnce() + 'static) -> RunOutcome {
        let request = LintRequest {
            root: self.root(),
            targets: vec![self.root().join("a.adoc"), self.root().join("sub")],
            offline: true,
            ..LintRequest::default()
        };
        test_seam::with_after_load(self.env(), Box::new(after_load), || {
            EngineLinter.lint(&request)
        })
    }
}

/// What the run reported: the codes of the inputs it left unchecked, the codes of its
/// incomplete errors, and the notices of its report.
struct Seen {
    unchecked: Vec<String>,
    errors: Vec<String>,
    notices: Vec<serde_json::Value>,
}

fn seen(outcome: &RunOutcome) -> Seen {
    let report = serde_json::to_value(&outcome.report).unwrap();
    let unchecked = report["documents"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|d| d["unchecked"].as_array().cloned().unwrap_or_default())
        .filter_map(|u| u["code"].as_str().map(str::to_owned))
        .collect();
    Seen {
        unchecked,
        errors: outcome.incomplete.iter().map(ToString::to_string).collect(),
        notices: report["notices"].as_array().cloned().unwrap_or_default(),
    }
}

/// The named directory's config was checked through its `extends`: the unknown rule that only
/// `sub/shared.toml` names is reported.
fn assert_extends_reached(notices: &[serde_json::Value]) {
    assert!(
        notices
            .iter()
            .any(|n| n["code"] == "config-unknown-rule"
                && n.to_string().contains("core:nope.shared")),
        "{notices:#?}"
    );
}

fn write_lock(path: &Path, text: &str) {
    fs::write(path, text).unwrap();
}

/// The control: with the lock pinning B from the start and the config naming B's source, the
/// same run in the same per-user directories passes every check of B and goes on to launch it,
/// so B is a trusted plugin that the run would start, and the swap case below holds only
/// through the handoff.
#[test]
fn heavy_the_trusted_second_version_is_launched_when_its_lock_is_the_one_loaded() {
    let project = Project::new();
    project.config("plugins/acme-b");
    write_lock(&project.lock_path(), &project.lock_b);
    let fired = Rc::new(Cell::new(false));
    let flag = Rc::clone(&fired);

    let outcome = project.lint(move || flag.set(true));

    let seen = seen(&outcome);
    assert!(fired.get(), "the checked load ran");
    assert_eq!(
        seen.unchecked,
        ["launcher-not-installed"],
        "{:?}",
        seen.errors
    );
    assert_extends_reached(&seen.notices);
}

/// Lock A is the lock the checked load read. After that load returns and before the route
/// preflight, lock B is committed, which pins the trusted, runnable version B. The preflight
/// checks the entry the load read, A, so the start finds a lock entry that changed and refuses
/// with `plugin-lock-changed` before any launch: neither B nor A would start.
#[test]
fn heavy_a_lock_committed_between_the_catalogue_load_and_the_preflight_refuses_the_start() {
    let project = Project::new();
    let (lock_path, lock_b) = (project.lock_path(), project.lock_b.clone());
    let fired = Rc::new(Cell::new(false));
    let flag = Rc::clone(&fired);

    let outcome = project.lint(move || {
        write_lock(&lock_path, &lock_b);
        flag.set(true);
    });

    let seen = seen(&outcome);
    assert!(fired.get(), "the lock was swapped after the checked load");
    assert_eq!(
        fs::read_to_string(project.lock_path()).unwrap(),
        project.lock_b
    );
    assert_eq!(seen.unchecked, ["plugin-lock-changed"], "{:?}", seen.errors);
    assert!(!outcome.report.summary.passed);
    assert_extends_reached(&seen.notices);
}
