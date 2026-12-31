//! Installed-binary tests for `slopvac doctor` (compat rows `cmd:doctor`, `opt:doctor:--format`,
//! `opt:doctor:--binary`, `opt:doctor:--config`; docs/contract/doctor.md).
//!
//! Every JSON document the binary prints in these tests is also validated against
//! `schemas/v3/doctor-report.schema.json`.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::support;
#[cfg(unix)]
use slopvac_fs::fork_fence::FencedCommand as _;

use std::fs;
use std::path::{Path, PathBuf};

use assert_cmd::Command;
use predicates::prelude::*;
use serde_json::{Value, json};

const LOCK: &str = include_str!("../../../../schemas/v3/conformance/plugins-lock/valid/full.toml");

/// An isolated world: a project directory, a home with no state, and a sentinel name that must
/// never reach the output.
struct World {
    root: tempfile::TempDir,
    /// Whether the update check is on. It is off by default, so an ordinary run never starts a
    /// refresh after the report.
    updates: bool,
}

impl World {
    fn new() -> Self {
        let root = tempfile::Builder::new()
            .prefix("sentinel-secret-")
            .tempdir()
            .unwrap();
        for dir in ["project", "home", "cache"] {
            fs::create_dir(root.path().join(dir)).unwrap();
        }
        Self {
            root,
            updates: false,
        }
    }

    /// A world for tests that read the update state: the check is on. Its cache is empty, stale
    /// or unreadable in most of them, so a refresh could start. The proxy below refuses every
    /// connection at once, so none reaches the network.
    fn with_updates() -> Self {
        Self {
            updates: true,
            ..Self::new()
        }
    }

    fn project(&self) -> PathBuf {
        self.root.path().join("project")
    }

    fn home(&self) -> PathBuf {
        self.root.path().join("home")
    }

    fn cache(&self) -> PathBuf {
        self.root.path().join("cache")
    }

    /// The plugin store root (`data` directory) the binary derives in this world.
    fn data_root(&self) -> PathBuf {
        if cfg!(windows) {
            self.home().join("slopvac").join("data")
        } else {
            self.root.path().join("xdg-data").join("slopvac")
        }
    }

    /// The directory that holds `trust.json` in this world.
    fn state_root(&self) -> PathBuf {
        if cfg!(windows) {
            self.home().join("slopvac").join("state")
        } else {
            self.root.path().join("xdg-state").join("slopvac")
        }
    }

    /// Point the data and state directories where `data_root` and `state_root` say. On Windows
    /// the binary derives them from `LOCALAPPDATA`, which `doctor()` already sets to the home.
    fn place_dirs(&self, cmd: &mut Command) {
        if !cfg!(windows) {
            cmd.env("XDG_DATA_HOME", self.root.path().join("xdg-data"))
                .env("XDG_STATE_HOME", self.root.path().join("xdg-state"));
        }
    }

    fn sentinel(&self) -> String {
        self.root
            .path()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned()
    }

    fn write(&self, rel: &str, body: &str) {
        let path = self.project().join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, body).unwrap();
    }

    /// `slopvac doctor` with a clean environment.
    fn doctor(&self) -> Command {
        self.doctor_with(Command::cargo_bin("slopvac").expect("binary builds"))
    }

    /// `doctor` on `cmd`, a command for some copy of the binary, with a clean environment.
    fn doctor_with(&self, mut cmd: Command) -> Command {
        for var in [
            "SLOPVAC_OFFLINE",
            "SLOPVAC_LOG",
            "SLOPVAC_CACHE_DIR",
            "XDG_CACHE_HOME",
            "XDG_DATA_HOME",
            "XDG_STATE_HOME",
            "LOCALAPPDATA",
            // Install detection reads these. A receipt or cargo home on the host would change
            // `install_method`, so the temporary home holds the only receipt directory.
            "AXOUPDATER_CONFIG_PATH",
            "XDG_CONFIG_HOME",
            "CARGO_HOME",
            "CI",
            "NO_UPDATE_NOTIFIER",
            "SLOPVAC_NO_UPDATE_CHECK",
            "DO_NOT_TRACK",
            "FORCE_COLOR",
            "CLICOLOR_FORCE",
        ] {
            cmd.env_remove(var);
        }
        if self.updates {
            // Port 9 on the loopback address refuses connections, for every proxy variable ureq reads.
            for var in ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"] {
                cmd.env(var, "http://127.0.0.1:9");
            }
        } else {
            cmd.env("SLOPVAC_NO_UPDATE_CHECK", "1");
        }
        cmd.env("NO_COLOR", "1")
            .env("HOME", self.home())
            .env("LOCALAPPDATA", self.home())
            .env("SLOPVAC_CACHE_DIR", self.cache())
            .current_dir(self.project())
            .arg("doctor");
        cmd
    }

    /// Run `doctor --format json`, check the schema and the sentinel, and return the exit code and
    /// the document.
    fn json(&self, extra: &[&str], tweak: impl FnOnce(&mut Command)) -> (i32, Value) {
        let mut cmd = self.doctor();
        cmd.args(["--format", "json"]).args(extra);
        tweak(&mut cmd);
        let output = cmd.output().unwrap();
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert!(
            !stdout.contains(&self.sentinel()),
            "an absolute path leaked:\n{stdout}"
        );
        let doc: Value = serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("{e}: {stdout}"));
        let errors: Vec<String> = validator()
            .iter_errors(&doc)
            .map(|e| format!("{}: {e}", e.instance_path()))
            .collect();
        assert!(errors.is_empty(), "schema errors: {errors:?}\n{stdout}");
        (output.status.code().unwrap(), doc)
    }
}

/// The published schema, with its siblings registered for `$ref`.
fn validator() -> jsonschema::Validator {
    support::published_validator("doctor-report.schema.json")
}

const CURRENT: &str = env!("CARGO_PKG_VERSION");

#[test]
fn text_is_the_default_format_and_ends_with_the_verdict() {
    let w = World::new();
    w.doctor()
        .assert()
        .code(0)
        .stdout(predicate::str::starts_with(format!(
            "slopvac {CURRENT} (unknown) on "
        )))
        .stdout(predicate::str::ends_with("ok\n"))
        .stdout(predicate::str::contains(
            "config: none found, defaults apply",
        ))
        .stdout(predicate::str::contains("sentinel-secret-").not());
}

#[test]
fn the_removed_binary_option_beats_a_broken_config_in_json_mode() {
    let w = World::new();
    w.write("slopvac.toml", "schema_version = [\n");
    let output = w
        .doctor()
        .args(["--json", "--binary", "vale"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty(), "no report is printed");
    assert_eq!(
        String::from_utf8(output.stderr).unwrap(),
        "error[removed-option]: --binary is removed in 3.0. Vale is gone.\n"
    );
}

#[test]
fn config_is_discovered_upward_and_stops_at_the_git_root() {
    let w = World::new();
    w.write("slopvac.toml", "schema_version = 3\n");
    fs::create_dir(w.project().join("docs")).unwrap();
    let (code, doc) = w.json(&[], |c| {
        c.current_dir(w.project().join("docs"));
    });
    assert_eq!(code, 0);
    assert_eq!(
        doc["config"]["sources"][0],
        json!({"layer": "project", "file": "<external>/slopvac.toml", "status": "ok", "error": null})
    );

    // A .git directory in `docs` ends the walk before it reaches the parent's file.
    fs::create_dir(w.project().join("docs/.git")).unwrap();
    let (_, doc) = w.json(&[], |c| {
        c.current_dir(w.project().join("docs"));
    });
    assert_eq!(doc["config"]["sources"], json!([]));
}

#[test]
fn a_file_in_the_working_directory_is_shown_relative_to_it() {
    let w = World::new();
    w.write("slopvac.toml", "schema_version = 3\n");
    let (_, doc) = w.json(&[], |_| {});
    assert_eq!(doc["config"]["sources"][0]["file"], "slopvac.toml");
}

#[test]
fn a_missing_config_file_fails_the_check() {
    let w = World::new();
    let (code, doc) = w.json(&["--config", "nope.toml"], |_| {});
    assert_eq!(code, 2);
    assert_eq!(doc["ok"], false);
    assert_eq!(doc["config"]["sources"][0]["status"], "missing");
}

/// The code of the first notice of `lint --format json` in the project with `args`.
fn lint_code(w: &World, args: &[&str]) -> Value {
    let mut cmd = Command::cargo_bin("slopvac").expect("binary builds");
    cmd.env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env("HOME", w.home())
        .env("SLOPVAC_CACHE_DIR", w.cache())
        .current_dir(w.project())
        .arg("lint")
        .args(args)
        .args(["--format", "json", "a.md"]);
    let out = cmd.output().unwrap();
    let report: Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!("{e}: {}", String::from_utf8_lossy(&out.stdout));
    });
    report["notices"][0]["code"].clone()
}

/// The code of a failing source is the code a lint run reports for the same config.
#[rstest::rstest]
#[case::missing_explicit(&["--config", "nope.toml"][..])]
#[case::directory_explicit(&["--config", "ci"][..])]
#[case::bad_value(&[][..])]
#[case::not_utf8_explicit(&["--config", "bad.toml"][..])]
fn a_failing_source_has_the_code_lint_reports(#[case] args: &[&str]) {
    let w = World::new();
    fs::create_dir(w.project().join("ci")).unwrap();
    w.write("a.md", "# A\n");
    w.write("slopvac.toml", "schema_version = 3\n[rules]\nfoo = 3\n");
    fs::write(w.project().join("bad.toml"), [0xff, 0xfe]).unwrap();
    let (_, doc) = w.json(args, |_| {});
    let sources = doc["config"]["sources"].as_array().unwrap();
    let failing = sources.iter().find(|s| s["status"] != "ok").unwrap();
    assert_eq!(failing["code"], lint_code(&w, args), "{doc}");
}

/// PR-justified: four binary runs, about 1.0 s on a debug build. It holds that doctor's JSON
/// report gives each broken config its status and echoes none of its content.
#[test]
fn broken_config_files_get_a_status_and_never_echo_their_content() {
    let w = World::new();
    for (body, status, needle) in [
        (
            "# 2.x\n[vale]\nbinary = \"vale\"\n",
            "legacy",
            "slopvac migrate",
        ),
        ("schema_version = 2\n", "legacy", "slopvac migrate"),
        (
            "schema_version = 4\n",
            "invalid",
            "unsupported schema_version: run `slopvac lint --config <entry config path> .`",
        ),
        ("password = \"hunter2\"\n{{{\n", "invalid", "line 2"),
    ] {
        w.write("slopvac.toml", body);
        let (code, doc) = w.json(&[], |_| {});
        assert_eq!(code, 2, "{body}");
        assert_eq!(doc["config"]["sources"][0]["status"], status, "{body}");
        let error = doc["config"]["sources"][0]["error"].as_str().unwrap();
        assert!(error.contains(needle), "{error}");
        assert!(!error.contains("hunter2"), "{error}");
    }
}

#[test]
fn doctor_reports_an_unreadable_config_that_stops_every_other_command() {
    let w = World::new();
    fs::write(w.project().join("slopvac.toml"), [0xff, 0xfe, 0x00]).unwrap();
    // Doctor runs, prints the document and exits 2 itself.
    let (code, doc) = w.json(&[], |_| {});
    assert_eq!(code, 2);
    assert_eq!(
        doc["config"]["sources"],
        json!([{"layer": "project", "file": "slopvac.toml", "status": "unreadable", "error": "not valid UTF-8", "code": "config-io"}])
    );
    // Any other command stops on the same file before it runs.
    Command::cargo_bin("slopvac")
        .unwrap()
        .current_dir(w.project())
        .env("HOME", w.home())
        .args(["rules"])
        .assert()
        .code(2)
        .stdout("")
        .stderr(predicate::str::starts_with("error[config-io]"));
    // And `doctor --help` is help, not a doctor run, so it skips the preflight.
    Command::cargo_bin("slopvac")
        .unwrap()
        .current_dir(w.project())
        .args(["doctor", "--help"])
        .assert()
        .code(0);
}

#[test]
fn an_oversize_config_is_unreadable() {
    let w = World::new();
    w.write("slopvac.toml", &"#".repeat(1024 * 1024 + 1));
    let (code, doc) = w.json(&[], |_| {});
    assert_eq!(code, 2);
    assert_eq!(
        doc["config"]["sources"],
        json!([{"layer": "project", "file": "slopvac.toml", "status": "unreadable", "error": "larger than 1048576 bytes", "code": "config-too-large"}])
    );
}

#[test]
fn a_directory_named_slopvac_toml_is_not_a_config() {
    let w = World::new();
    fs::create_dir(w.project().join("slopvac.toml")).unwrap();
    let (code, doc) = w.json(&[], |_| {});
    assert_eq!(code, 0);
    assert_eq!(doc["config"], json!({"ok": true, "sources": []}));
}

#[test]
fn a_config_option_that_names_a_directory_is_unreadable() {
    let w = World::new();
    fs::create_dir(w.project().join("ci")).unwrap();
    let (code, doc) = w.json(&["--config", "ci"], |_| {});
    assert_eq!(code, 2);
    assert_eq!(
        doc["config"]["sources"],
        json!([{"layer": "explicit", "file": "ci", "status": "unreadable", "error": "cannot read the file", "code": "config-not-found"}])
    );
}

/// A config source entry. A failing one gives its fixed message and the code a run reports.
fn source(layer: &str, file: &str, status: &str, error: Option<(&str, &str)>) -> Value {
    match error {
        None => json!({"layer": layer, "file": file, "status": status, "error": null}),
        Some((error, code)) => {
            json!({"layer": layer, "file": file, "status": status, "error": error, "code": code})
        }
    }
}

#[test]
fn every_extended_file_is_listed_once_in_the_order_it_is_read() {
    let w = World::new();
    // slopvac.toml extends a and b, and both extend c: c is read once, under a.
    w.write(
        "slopvac.toml",
        "schema_version = 3\nextends = [\"conf/a.toml\", \"conf/b.toml\"]\n",
    );
    w.write(
        "conf/a.toml",
        "schema_version = 3\nextends = [\"c.toml\"]\n",
    );
    w.write(
        "conf/b.toml",
        "schema_version = 3\nextends = [\"c.toml\"]\n",
    );
    w.write("conf/c.toml", "schema_version = 3\n");
    let (code, doc) = w.json(&[], |_| {});
    assert_eq!(code, 0);
    assert_eq!(
        doc["config"],
        json!({"ok": true, "sources": [
            source("project", "slopvac.toml", "ok", None),
            source("extends", "conf/a.toml", "ok", None),
            source("extends", "conf/c.toml", "ok", None),
            source("extends", "conf/b.toml", "ok", None),
        ]})
    );
}

#[test]
fn the_config_option_lists_its_extended_files() {
    let w = World::new();
    w.write("slopvac.toml", "{{{ not toml");
    w.write(
        "ci/other.toml",
        "schema_version = 3\nextends = [\"base.toml\"]\n",
    );
    w.write("ci/base.toml", "schema_version = 3\n");
    let (code, doc) = w.json(&["--config", "ci/other.toml"], |_| {});
    assert_eq!(code, 0);
    assert_eq!(
        doc["config"]["sources"],
        json!([
            source("explicit", "ci/other.toml", "ok", None),
            source("extends", "ci/base.toml", "ok", None),
        ])
    );
}

#[test]
fn a_plugin_config_is_not_listed() {
    let w = World::new();
    w.write(
        "slopvac.toml",
        "schema_version = 3\nextends = [\"nopack:base\"]\n",
    );
    let (code, doc) = w.json(&[], |_| {});
    assert_eq!(code, 2);
    assert_eq!(
        doc["config"]["sources"],
        json!([source(
            "project",
            "slopvac.toml",
            "invalid",
            Some((
                "an `extends` entry names a plugin config that is not available (line 2): run `slopvac lint --config <entry config path> .`",
                "config-extends-missing"
            ))
        )])
    );
}

/// A file whose later `extends` entry is refused keeps its place in the read order, and the file
/// that its earlier entry loaded stays listed after it.
#[test]
fn a_file_refused_on_a_later_extends_entry_keeps_the_file_it_already_loaded() {
    let w = World::new();
    w.write(
        "slopvac.toml",
        "schema_version = 3\nextends = [\"base.toml\", \"slopvac.toml\"]\n",
    );
    w.write("base.toml", "schema_version = 3\n");
    let (code, doc) = w.json(&[], |_| {});
    assert_eq!(code, 2);
    assert_eq!(
        doc["config"],
        json!({"ok": false, "sources": [
            source(
                "project",
                "slopvac.toml",
                "invalid",
                Some((
                    "the `extends` entries form a loop (line 2): run `slopvac lint --config <entry config path> .`",
                    "config-extends-cycle"
                ))
            ),
            source("extends", "base.toml", "ok", None),
        ]})
    );
}

const EXTENDS_BASE: &str = "schema_version = 3\nextends = [\"base.toml\", \"never.toml\"]\n";

#[rstest::rstest]
#[case::missing(None, "missing", "file not found", "config-extends-missing")]
#[case::oversize(
    Some(vec![b'#'; 1024 * 1024 + 1]),
    "unreadable",
    "larger than 1048576 bytes",
    "config-too-large"
)]
#[case::not_utf8(
    Some(vec![0xff, 0xfe]),
    "unreadable",
    "cannot read the file",
    "config-io"
)]
fn an_extended_file_that_cannot_be_read_gets_the_status_and_ends_the_list(
    #[case] body: Option<Vec<u8>>,
    #[case] status: &str,
    #[case] error: &str,
    #[case] cause: &str,
) {
    let w = World::new();
    w.write("slopvac.toml", EXTENDS_BASE);
    w.write("never.toml", "schema_version = 3\n");
    if let Some(body) = body {
        fs::write(w.project().join("base.toml"), body).unwrap();
    }
    let (code, doc) = w.json(&[], |_| {});
    assert_eq!(code, 2);
    assert_eq!(
        doc["config"],
        json!({"ok": false, "sources": [
            source("project", "slopvac.toml", "ok", None),
            source("extends", "base.toml", status, Some((error, cause))),
        ]})
    );
}

#[rstest::rstest]
#[case::missing(
    "gone/child.toml",
    "missing",
    "file not found",
    "config-extends-missing"
)]
#[case::file_ancestor(
    "base/child.toml",
    "missing",
    "file not found",
    "config-extends-missing"
)]
#[case::directory("dir.toml", "unreadable", "cannot read the file", "config-io")]
fn an_extends_target_is_classified_from_the_diagnostic_code(
    #[case] target: &str,
    #[case] status: &str,
    #[case] error: &str,
    #[case] cause: &str,
) {
    let w = World::new();
    w.write(
        "slopvac.toml",
        &format!("schema_version = 3\nextends = [{target:?}]\n"),
    );
    fs::write(w.project().join("base"), "x").unwrap();
    fs::create_dir(w.project().join("dir.toml")).unwrap();
    let (code, doc) = w.json(&[], |_| {});
    assert_eq!(code, 2);
    assert_eq!(
        doc["config"],
        json!({"ok": false, "sources": [
            source("project", "slopvac.toml", "ok", None),
            source("extends", target, status, Some((error, cause))),
        ]})
    );
}

#[rstest::rstest]
#[case::not_toml(
    "schema_version = 3\n{{{\n",
    "invalid",
    "not valid TOML (line 2): run `slopvac lint --config <entry config path> .`",
    "config-parse"
)]
#[case::legacy(
    "[vale]\nbinary = \"vale\"\n",
    "legacy",
    "2.x configuration: run `slopvac migrate`",
    "config-legacy-version"
)]
#[case::newer(
    "schema_version = 4\n",
    "invalid",
    "unsupported schema_version: run `slopvac lint --config <entry config path> .`",
    "config-unsupported-version"
)]
#[case::unknown_key(
    "schema_version = 3\nbogus = 1\n",
    "invalid",
    "unknown key (line 2): run `slopvac lint --config <entry config path> .`",
    "config-unknown-key"
)]
#[case::bad_value(
    "schema_version = 3\n[network]\noffline = \"yes\"\n",
    "invalid",
    "invalid configuration (line 3): run `slopvac lint --config <entry config path> .`",
    "config-invalid-type"
)]
#[case::extends_loop(
    "schema_version = 3\nextends = [\"slopvac.toml\"]\n",
    "invalid",
    "the `extends` entries form a loop (line 2): run `slopvac lint --config <entry config path> .`",
    "config-extends-cycle"
)]
fn a_refused_extended_file_gets_a_fixed_message_and_ends_the_list(
    #[case] body: &str,
    #[case] status: &str,
    #[case] error: &str,
    #[case] cause: &str,
) {
    let w = World::new();
    w.write("slopvac.toml", EXTENDS_BASE);
    w.write("never.toml", "schema_version = 3\n");
    w.write("base.toml", body);
    let (code, doc) = w.json(&[], |_| {});
    assert_eq!(code, 2);
    assert_eq!(
        doc["config"],
        json!({"ok": false, "sources": [
            source("project", "slopvac.toml", "ok", None),
            source("extends", "base.toml", status, Some((error, cause))),
        ]})
    );
}

#[test]
fn a_chain_over_its_depth_budget_makes_the_file_that_passes_it_invalid() {
    let w = World::new();
    // Each file extends the next: 40 levels is over the depth budget of 32.
    w.write(
        "slopvac.toml",
        "schema_version = 3\nextends = [\"f1.toml\"]\n",
    );
    for n in 1..40 {
        w.write(
            &format!("f{n}.toml"),
            &format!("schema_version = 3\nextends = [\"f{}.toml\"]\n", n + 1),
        );
    }
    w.write("f40.toml", "schema_version = 3\n");
    let (code, doc) = w.json(&[], |_| {});
    assert_eq!(code, 2);
    let sources = doc["config"]["sources"].as_array().unwrap();
    let (last, before) = sources.split_last().unwrap();
    assert_eq!(last["status"], "invalid");
    assert_eq!(
        last["error"],
        "the `extends` chain is over its budget (line 2): run `slopvac lint --config <entry config path> .`"
    );
    assert!(before.iter().all(|s| s["status"] == "ok"), "{sources:?}");
    assert_eq!(sources[0]["layer"], "project");
    assert!(
        sources[1..].iter().all(|s| s["layer"] == "extends"),
        "{sources:?}"
    );
}

#[test]
fn a_2x_dotfile_met_by_the_search_is_listed_as_the_project_layer() {
    let w = World::new();
    w.write(".slopvac.toml", "[vale]\nbinary = \"vale\"\n");
    let (code, doc) = w.json(&[], |_| {});
    assert_eq!(code, 2);
    assert_eq!(
        doc["config"]["sources"],
        json!([source(
            "project",
            ".slopvac.toml",
            "legacy",
            Some((
                "2.x configuration: run `slopvac migrate`",
                "config-legacy-version"
            ))
        )])
    );
}

#[test]
fn a_config_that_does_not_resolve_turns_update_checks_off() {
    let w = World::with_updates();
    w.write("slopvac.toml", "schema_version = 3\nbogus = 1\n");
    let (code, doc) = w.json(&[], |_| {});
    assert_eq!(code, 2);
    assert_eq!(doc["update"]["checks"], "disabled");
    assert_eq!(doc["update"]["disabled_by"], "config");
}

#[test]
fn offline_set_in_an_extended_file_is_a_config_source() {
    let w = World::new();
    w.write(
        "slopvac.toml",
        "schema_version = 3\nextends = [\"base.toml\"]\n[network]\noffline = false\n",
    );
    w.write(
        "base.toml",
        "schema_version = 3\n[network]\noffline = true\n",
    );
    let (_, doc) = w.json(&[], |_| {});
    assert_eq!(
        doc["offline"],
        json!({"effective": true, "sources": ["config"]})
    );
}

#[test]
fn offline_lists_every_source_that_turned_it_on() {
    let w = World::new();
    w.write(
        "slopvac.toml",
        "schema_version = 3\n[network]\noffline = true\n",
    );
    let (_, doc) = w.json(&["--offline"], |c| {
        c.env("SLOPVAC_OFFLINE", "1");
    });
    assert_eq!(
        doc["offline"],
        json!({"effective": true, "sources": ["flag", "env", "config"]})
    );
    let (_, doc) = w.json(&[], |_| {});
    assert_eq!(
        doc["offline"],
        json!({"effective": true, "sources": ["config"]})
    );
    w.write(
        "slopvac.toml",
        "schema_version = 3\n[network]\noffline = false\n",
    );
    let (_, doc) = w.json(&[], |_| {});
    assert_eq!(doc["offline"]["effective"], false);
}

fn cache_entry(w: &World, latest: &str) {
    fs::write(
        w.cache().join("update-check.json"),
        json!({"checked_at": 1_790_000_000u64, "latest": latest}).to_string(),
    )
    .unwrap();
}

#[test]
fn update_state_comes_from_the_cached_check() {
    let w = World::with_updates();
    let (_, unknown) = w.json(&[], |_| {});
    assert_eq!(unknown["update"]["state"], "unknown");
    assert_eq!(unknown["update"]["latest"], Value::Null);

    for (latest, state) in [("99.0.0", "available"), (CURRENT, "current")] {
        cache_entry(&w, latest);
        let (code, doc) = w.json(&[], |_| {});
        assert_eq!(code, 0, "an available update is not a problem");
        assert_eq!(doc["update"]["state"], state, "{latest}");
        assert_eq!(doc["update"]["latest"], latest);
        assert_eq!(doc["update"]["checked_at"], 1_790_000_000u64);
        assert_eq!(doc["update"]["checks"], "enabled");
    }
    fs::write(w.cache().join("update-check.json"), "not json").unwrap();
    let (_, doc) = w.json(&[], |_| {});
    assert_eq!(doc["update"]["state"], "unknown");
}

#[test]
fn heavy_update_checks_report_why_they_are_off() {
    let w = World::with_updates();
    w.write(
        "slopvac.toml",
        "schema_version = 3\n[network]\nupdate_check = false\n",
    );
    let (_, doc) = w.json(&[], |_| {});
    assert_eq!(doc["update"]["disabled_by"], "config");
    w.write("slopvac.toml", "schema_version = 3\n");

    for (var, why) in [
        ("DO_NOT_TRACK", "env"),
        ("NO_UPDATE_NOTIFIER", "env"),
        ("SLOPVAC_NO_UPDATE_CHECK", "env"),
        ("CI", "ci"),
        ("SLOPVAC_OFFLINE", "offline"),
    ] {
        let (_, doc) = w.json(&[], |c| {
            c.env(var, "1");
        });
        assert_eq!(doc["update"]["checks"], "disabled", "{var}");
        assert_eq!(doc["update"]["disabled_by"], why, "{var}");
    }
    // Offline wins over CI: it is the stronger, sticky reason.
    let (_, doc) = w.json(&[], |c| {
        c.env("CI", "1").env("SLOPVAC_OFFLINE", "1");
    });
    assert_eq!(doc["update"]["disabled_by"], "offline");
}

#[test]
fn the_lockfile_lists_each_plugin_with_its_state() {
    let w = World::new();
    w.write(".slopvac/plugins.lock", LOCK);
    let (code, doc) = w.json(&[], |c| w.place_dirs(c));
    assert_eq!(code, 0);
    assert_eq!(
        doc["plugins"]["lockfile"],
        json!({"file": ".slopvac/plugins.lock", "status": "ok", "error": null})
    );
    let items = doc["plugins"]["items"].as_array().unwrap();
    let ids: Vec<&str> = items.iter().map(|p| p["id"].as_str().unwrap()).collect();
    let mut sorted = ids.clone();
    sorted.sort_unstable();
    assert_eq!(ids, sorted, "sorted by id");
    assert_eq!(ids.len(), 4);
    let tagger = items.iter().find(|p| p["id"] == "acme-tagger").unwrap();
    assert_eq!(
        *tagger,
        json!({"id": "acme-tagger", "version": "0.3.1", "kind": "code", "state": "not-installed"})
    );
}

#[test]
fn an_invalid_lockfile_fails_the_check() {
    let w = World::new();
    w.write(
        ".slopvac/plugins.lock",
        "schema_version = 3\n[[plugins]]\nid = \"BAD ID\"\n",
    );
    let (code, doc) = w.json(&[], |_| {});
    assert_eq!(code, 2);
    assert_eq!(doc["ok"], false);
    assert_eq!(doc["plugins"]["lockfile"]["status"], "invalid");
    assert_eq!(doc["plugins"]["items"], json!([]));
    assert!(doc["plugins"]["lockfile"]["error"].as_str().is_some());
}

#[test]
fn trust_reports_counts_and_fingerprints_but_never_keys() {
    use slopvac_plugins::sign::{PinScope, PublicKey};
    use slopvac_plugins::trust::{DeclSummary, TrustRecord, TrustStore};
    let w = World::new();
    let store = TrustStore::open(w.state_root());
    let key = minisign::KeyPair::generate_unencrypted_keypair()
        .unwrap()
        .pk
        .to_base64();
    store
        .pin_key(
            &PinScope::new("ghcr.io", "acme"),
            &PublicKey::from_base64(&key).unwrap(),
            "2026-11-15T00:00:00Z",
        )
        .unwrap();
    store
        .record(TrustRecord {
            hash: "sha256:".to_owned() + &"a".repeat(64),
            name: "acme-tagger".into(),
            version: Some("0.3.1".into()),
            source: "oci:ghcr.io/acme/p@sha256:x".into(),
            key_fingerprint: None,
            manifest_digest: None,
            key_id: None,
            trust_key_id: None,
            declaration: DeclSummary {
                network: false,
                hooks: vec![],
                hook_formats: Some(std::collections::BTreeMap::new()),
                required_features: vec![],
                optional_features: vec![],
            },
            recorded_at: "2026-11-15T00:00:00Z".into(),
        })
        .unwrap();
    let (code, doc) = w.json(&[], |c| w.place_dirs(c));
    assert_eq!(code, 0);
    assert_eq!(doc["trust"]["status"], "ok");
    assert_eq!(doc["trust"]["trusted_plugins"], 1);
    let pin = &doc["trust"]["pinned_keys"][0];
    assert_eq!(pin["registry"], "ghcr.io");
    assert_eq!(pin["namespace"], "acme");
    assert_eq!(pin["fingerprint"].as_str().unwrap().len(), 64);
    assert!(
        !doc.to_string().contains(&key),
        "the key itself was printed"
    );
}

#[test]
fn a_damaged_trust_store_fails_the_check() {
    let w = World::new();
    fs::create_dir_all(w.state_root()).unwrap();
    fs::write(w.state_root().join("trust.json"), "{broken").unwrap();
    let (code, doc) = w.json(&[], |c| w.place_dirs(c));
    assert_eq!(code, 2);
    assert_eq!(doc["trust"]["status"], "unreadable");
    assert_eq!(doc["ok"], false);
}

#[test]
fn directories_show_where_they_are_how_chosen_and_how_big() {
    let w = World::new();
    fs::write(w.cache().join("a"), vec![0u8; 100]).unwrap();
    fs::create_dir(w.cache().join("sub")).unwrap();
    fs::write(w.cache().join("sub/b"), vec![0u8; 23]).unwrap();
    let (_, doc) = w.json(&[], |_| {});
    let cache = &doc["directories"]["cache"];
    assert_eq!(cache["source"], "SLOPVAC_CACHE_DIR");
    assert_eq!(cache["exists"], true);
    assert_eq!(cache["bytes"], 123);
    assert_eq!(cache["truncated"], false);
    assert_eq!(cache["path"], "$SLOPVAC_CACHE_DIR");

    let data = &doc["directories"]["data"];
    assert!(cfg!(windows) || data["source"] == "default", "{data}");
    assert_eq!(data["exists"], false);
    assert_eq!(data["bytes"], Value::Null);

    let (_, doc) = w.json(&[], |c| {
        c.env("XDG_DATA_HOME", w.root.path().join("xdg-data"));
    });
    if !cfg!(windows) {
        assert_eq!(doc["directories"]["data"]["source"], "XDG_DATA_HOME");
    }
}

/// Without `HOME`, the directories sit below the account home, as the plugin commands resolve
/// them, and each prints its home-relative location.
#[test]
fn without_a_home_the_directories_fall_back_to_the_account_home() {
    if cfg!(windows) {
        return;
    }
    let w = World::new();
    let (_, doc) = w.json(&[], |c| {
        c.env_remove("HOME")
            .env_remove("SLOPVAC_CACHE_DIR")
            .env_remove("XDG_CACHE_HOME")
            .env_remove("XDG_DATA_HOME")
            .env_remove("XDG_STATE_HOME");
    });
    for (name, shown) in [
        ("cache", "~/.cache/slopvac"),
        ("data", "~/.local/share/slopvac"),
        ("state", "~/.local/state/slopvac"),
    ] {
        let d = &doc["directories"][name];
        assert_eq!(d["path"], shown, "{name}");
        assert_eq!(d["source"], "default", "{name}");
    }
}

/// Doctor only reports: a state directory variable that is not UTF-8 leaves the directory
/// unresolved, and the exit status is unchanged.
#[cfg(unix)]
#[test]
fn a_non_utf8_state_home_is_unresolved() {
    use std::os::unix::ffi::OsStringExt as _;
    let w = World::new();
    let (code, doc) = w.json(&[], |c| {
        c.env(
            "XDG_STATE_HOME",
            std::ffi::OsString::from_vec(b"/tmp/\xff".to_vec()),
        );
    });
    assert_eq!(code, 0);
    let state = &doc["directories"]["state"];
    assert_eq!(state["path"], "<unresolved>", "{state}");
    assert_eq!(state["source"], "unresolved", "{state}");
}

#[test]
fn doctor_changes_nothing_on_disk() {
    let w = World::new();
    w.write("slopvac.toml", "schema_version = 3\n");
    w.write(".slopvac/plugins.lock", LOCK);
    // Every path, with the bytes of each file.
    let snapshot = |dir: &Path| -> Vec<(PathBuf, Option<Vec<u8>>)> {
        let mut found = Vec::new();
        let mut stack = vec![dir.to_owned()];
        while let Some(d) = stack.pop() {
            for e in fs::read_dir(d).unwrap().flatten() {
                let path = e.path();
                if path.is_dir() {
                    stack.push(path.clone());
                    found.push((path, None));
                } else {
                    let bytes = fs::read(&path).unwrap();
                    found.push((path, Some(bytes)));
                }
            }
        }
        found.sort();
        found
    };
    let before = snapshot(w.root.path());
    // The fixture sets `SLOPVAC_NO_UPDATE_CHECK=1`. Policy lets `doctor` write the update cache,
    // and `tests/update_notice.rs` covers that. This test pins that `doctor` writes nothing else.
    w.json(&[], |_| {});
    w.doctor().assert().code(0);
    assert_eq!(snapshot(w.root.path()), before);
}

/// Both formats of a run, for leak checks.
fn both_formats(w: &World) -> (Value, String) {
    let (_, doc) = w.json(&[], |_| {});
    let text = String::from_utf8(w.doctor().output().unwrap().stdout).unwrap();
    (doc, text)
}

#[test]
fn heavy_lockfile_errors_say_where_and_never_echo_file_content() {
    const LEAK: &str = "LEAKME-4242";
    let bad_digest = format!(
        "schema_version = 3\n[[plugins]]\nid = \"acme\"\nkind = \"data\"\nversion = \"1.0.0\"\nslopvac_api = 1\nsource = \"oci://ghcr.io/acme/p:1\"\ndigest = \"sha256:{LEAK}\"\n"
    );
    let bad_id = format!("schema_version = 3\n[[plugins]]\nid = \"{LEAK} BAD\"\n");
    let unknown_key = format!("schema_version = 3\n[[plugins]]\n{LEAK} = 1\n");
    let syntax = format!("schema_version = 3\n{LEAK} = = =\n");
    let w = World::new();
    for (body, want) in [
        (bad_digest, "invalid value at /plugins/0/digest"),
        (bad_id, "invalid value at /plugins/0"),
        (unknown_key, "invalid value at /plugins/0"),
        (syntax, "not a valid lockfile"),
    ] {
        w.write(".slopvac/plugins.lock", &body);
        let (doc, text) = both_formats(&w);
        assert_eq!(doc["plugins"]["lockfile"]["status"], "invalid", "{body}");
        assert_eq!(doc["plugins"]["lockfile"]["error"], want, "{body}");
        assert!(!doc.to_string().contains(LEAK), "json leaked for {body}");
        assert!(!text.contains(LEAK), "text leaked for {body}");
        assert!(text.contains(want), "text: {text}");
    }
}

/// The manifest of a data plugin `acme-docs` 1.2.0 that provides nothing.
const ACME_DOCS_MANIFEST: &str = "schema_version = 3\nid = \"acme-docs\"\nversion = \"1.2.0\"\n\
                                  slopvac_api = 1\nkind = \"data\"\n\n[provides]\n";

/// Installs a tree of `files` in the store the way `plugins sync` lays out a git source: a tree
/// named by its hash and a ref from the lock digest, which is that hash. Writes a lock with one data plugin `acme-docs` 1.2.0 from a git source pinned
/// to that hash, so the entry needs no signature. Returns the tree directory.
fn install_git_plugin(w: &World, files: &[(&str, &str)]) -> PathBuf {
    use slopvac_plugins::extract::tree_hash_as;
    use slopvac_plugins::sync::Store;
    let data_root = w.data_root();
    let store = Store::new(&data_root);
    for dir in ["trees", "blobs", "refs"] {
        fs::create_dir_all(data_root.join(dir)).unwrap();
    }
    let scratch = data_root.join("trees/scratch");
    fs::create_dir_all(&scratch).unwrap();
    for (name, body) in files {
        fs::write(scratch.join(name), body).unwrap();
    }
    let hash = tree_hash_as(&scratch, slopvac_plugins::extract::ExecSource::Modes).unwrap();
    let tree = store.tree_dir(&hash);
    fs::rename(&scratch, &tree).unwrap();
    fs::write(data_root.join("refs").join(hash.hex()), hash.hex()).unwrap();
    w.write(
        ".slopvac/plugins.lock",
        &format!(
            "schema_version = 3\n\n[[plugins]]\nid = \"acme-docs\"\nkind = \"data\"\n\
             version = \"1.2.0\"\nslopvac_api = 1\n\
             source = \"git+https://github.com/acme/docs@{}\"\ndigest = \"{}\"\n",
            "0".repeat(40),
            hash.as_str()
        ),
    );
    tree
}

/// The report entry of plugin `id`.
fn plugin_entry<'a>(doc: &'a Value, id: &str) -> &'a Value {
    doc["plugins"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == id)
        .unwrap()
}

#[test]
fn an_intact_installed_plugin_is_recorded_and_a_tampered_one_fails_the_check() {
    let w = World::new();
    let tree = install_git_plugin(&w, &[("slopvac-plugin.toml", ACME_DOCS_MANIFEST)]);
    let state_of = |doc: &Value, id: &str| -> String {
        plugin_entry(doc, id)["state"].as_str().unwrap().to_owned()
    };
    // A data plugin's content needs trust, so until the user trusts it, it awaits trust.
    let (_, doc) = w.json(&[], |c: &mut Command| w.place_dirs(c));
    let acme = plugin_entry(&doc, "acme-docs");
    assert_eq!(acme["load"]["code"], "plugin-untrusted", "{acme}");
    let lock = slopvac_plugins::lock::read_project_lock(&w.project(), false).unwrap();
    let digest = lock.plugins()[0].digest.as_str().to_owned();
    let trust = slopvac_plugins::trust::data_trust_hash("acme-docs", &digest).to_string();
    let with_data = |c: &mut Command| {
        w.place_dirs(c);
        c.env("SLOPVAC_TRUST", &trust);
    };

    let (code, doc) = w.json(&[], with_data);
    let acme = plugin_entry(&doc, "acme-docs");
    assert_eq!(state_of(&doc, "acme-docs"), "recorded", "{acme}");
    assert_eq!(acme["load"]["status"], "loaded", "{acme}");
    assert_eq!(code, 0, "{doc}");
    assert_eq!(doc["ok"], true);

    let evil = ACME_DOCS_MANIFEST.replace("1.2.0", "6.6.6");
    fs::write(tree.join("slopvac-plugin.toml"), &evil).unwrap();
    let (code, doc) = w.json(&[], with_data);
    assert_eq!(code, 2);
    assert_eq!(doc["ok"], false);
    assert_eq!(state_of(&doc, "acme-docs"), "tampered");
    // Doctor repairs nothing: the edited file is still there.
    assert_eq!(
        fs::read_to_string(tree.join("slopvac-plugin.toml")).unwrap(),
        evil
    );

    let mut cmd = w.doctor();
    with_data(&mut cmd);
    cmd.assert()
        .code(2)
        .stdout(predicate::str::contains("acme-docs 1.2.0 (data) tampered"))
        .stdout(predicate::str::ends_with("problems found\n"));
}

/// An intact tree is recorded, but a tree that holds no plugin manifest does not load. Doctor's
/// load refuses it, and a refusal fails the check (doctor.md, section 2.4).
#[test]
fn an_intact_tree_without_a_plugin_manifest_is_refused_and_fails_the_check() {
    let w = World::new();
    install_git_plugin(&w, &[("pack.toml", "id = \"acme-docs\"\n")]);
    let (code, doc) = w.json(&[], |c| w.place_dirs(c));
    let acme = plugin_entry(&doc, "acme-docs");
    assert_eq!(acme["state"], "recorded", "{acme}");
    assert_eq!(acme["load"]["status"], "refused", "{acme}");
    assert!(acme["load"]["code"].is_string(), "{acme}");
    assert_eq!(code, 2);
    assert_eq!(doc["ok"], false);
}

#[cfg(unix)]
#[test]
fn an_unreadable_trust_store_is_reported_not_called_absent() {
    use std::os::unix::fs::PermissionsExt;
    if rustix::process::geteuid().is_root() {
        return; // root ignores permission bits
    }
    let w = World::new();
    let dir = w.state_root();
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("trust.json"), "{}").unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o000)).unwrap();
    let result = w.json(&[], |c| w.place_dirs(c));
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    let (code, doc) = result;
    assert_eq!(code, 2);
    assert_eq!(doc["trust"]["status"], "unreadable");
    assert_eq!(doc["ok"], false);
}

#[cfg(unix)]
#[test]
fn a_fifo_trust_file_does_not_hang_doctor() {
    let w = World::new();
    fs::create_dir_all(w.state_root()).unwrap();
    assert!(
        std::process::Command::new("mkfifo")
            .arg(w.state_root().join("trust.json"))
            .status_fenced()
            .unwrap()
            .success()
    );
    let (code, doc) = w.json(&[], |c| {
        w.place_dirs(c);
        c.timeout(std::time::Duration::from_secs(20));
    });
    assert_eq!(code, 2);
    assert_eq!(doc["trust"]["status"], "unreadable");
}

/// Write a hand-made `trust.json` whose single pin is `pin`.
fn write_trust(w: &World, pin: &Value) {
    fs::create_dir_all(w.state_root()).unwrap();
    let doc = json!({"schema_version": 2, "records": [], "pins": [pin]});
    fs::write(w.state_root().join("trust.json"), doc.to_string()).unwrap();
}

fn pin(namespace: &str, fingerprint: &str, key: &str) -> Value {
    json!({
        "registry": "ghcr.io",
        "namespace": namespace,
        "fingerprint": fingerprint,
        "key": key,
        "pinned_at": "2026-11-15T00:00:00Z",
    })
}

#[test]
fn nightly_stored_trust_text_is_validated_before_it_is_printed() {
    const LEAK: &str = "LEAKME-9191";
    let good = minisign::KeyPair::generate_unencrypted_keypair()
        .unwrap()
        .pk;
    let good_key = good.to_base64();
    let other = minisign::KeyPair::generate_unencrypted_keypair()
        .unwrap()
        .pk;
    // The fingerprint of `good`, as the trust store derives it.
    let real = slopvac_plugins::sign::PublicKey::from_base64(&good_key)
        .unwrap()
        .fingerprint();
    let wrong = slopvac_plugins::sign::PublicKey::from_base64(&other.to_base64())
        .unwrap()
        .fingerprint();
    let cases = [
        ("an unparsable key", pin("acme", &real, LEAK)),
        ("an altered fingerprint", pin("acme", &wrong, &good_key)),
        (
            "a fingerprint that is not hex",
            pin("acme", LEAK, &good_key),
        ),
        (
            "a namespace with a path",
            pin(&format!("../../{LEAK}"), &real, &good_key),
        ),
        (
            "an uppercase namespace",
            pin(&format!("Acme-{LEAK}"), &real, &good_key),
        ),
        (
            "an overlong namespace",
            pin(&"a".repeat(65), &real, &good_key),
        ),
        ("a registry that is not a host", {
            let mut p = pin("acme", &real, &good_key);
            p["registry"] = json!(format!("evil.example/{LEAK}\u{1b}[31m"));
            p
        }),
        ("a registry port with leading zeros past five digits", {
            let mut p = pin("acme", &real, &good_key);
            p["registry"] = json!("ghcr.io:000443");
            p
        }),
    ];
    for (what, bad) in cases {
        let w = World::new();
        write_trust(&w, &bad);
        let (code, doc) = w.json(&[], |c| w.place_dirs(c));
        assert_eq!(code, 2, "{what}");
        assert_eq!(doc["ok"], false, "{what}");
        assert_eq!(doc["trust"]["status"], "unreadable", "{what}");
        assert_eq!(
            doc["trust"]["error"], "the trust store holds an invalid pinned key",
            "{what}"
        );
        assert_eq!(doc["trust"]["pinned_keys"], json!([]), "{what}");
        let text = String::from_utf8({
            let mut cmd = w.doctor();
            w.place_dirs(&mut cmd);
            cmd.output().unwrap().stdout
        })
        .unwrap();
        assert!(!doc.to_string().contains(LEAK), "{what}: json leaked");
        assert!(!text.contains(LEAK), "{what}: text leaked");
    }

    // The same store with a valid pin is accepted, and the printed fingerprint is the derived one.
    let w = World::new();
    write_trust(&w, &pin("acme", &real, &good_key));
    let (code, doc) = w.json(&[], |c| w.place_dirs(c));
    assert_eq!(code, 0);
    assert_eq!(
        doc["trust"]["pinned_keys"],
        json!([{"registry": "ghcr.io", "namespace": "acme", "fingerprint": real}])
    );
}

/// The stored registry spellings that name pins are reported lowercase, without the default
/// port, with a nondefault port kept, and sorted by host before namespace.
#[test]
fn pinned_registries_are_reported_normalized_and_host_first() {
    let good = minisign::KeyPair::generate_unencrypted_keypair()
        .unwrap()
        .pk
        .to_base64();
    let real = slopvac_plugins::sign::PublicKey::from_base64(&good)
        .unwrap()
        .fingerprint();
    let stored = [
        ("Registry.Example.COM:05000", "zeta"),
        ("GHCR.io:443", "beta"),
        ("ghcr.io", "alpha"),
        ("a.example", "zeta"),
    ];
    let w = World::new();
    fs::create_dir_all(w.state_root()).unwrap();
    let pins: Vec<Value> = stored
        .iter()
        .map(|(registry, namespace)| {
            let mut p = pin(namespace, &real, &good);
            p["registry"] = json!(registry);
            p
        })
        .collect();
    let doc = json!({"schema_version": 2, "records": [], "pins": pins});
    fs::write(w.state_root().join("trust.json"), doc.to_string()).unwrap();
    let (code, doc) = w.json(&[], |c| w.place_dirs(c));
    assert_eq!(code, 0);
    let reported: Vec<(String, String)> = doc["trust"]["pinned_keys"]
        .as_array()
        .unwrap()
        .iter()
        .map(|k| {
            (
                k["registry"].as_str().unwrap().to_owned(),
                k["namespace"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    let expected: Vec<(String, String)> = [
        ("a.example", "zeta"),
        ("ghcr.io", "alpha"),
        ("ghcr.io", "beta"),
        ("registry.example.com:5000", "zeta"),
    ]
    .map(|(r, n)| (r.to_owned(), n.to_owned()))
    .into();
    assert_eq!(reported, expected);
}

/// The directory with links resolved, as the OS reports the working directory. On Windows
/// `canonicalize` adds the `\\?\` prefix, which the working directory does not have.
fn resolved(path: &Path) -> PathBuf {
    let real = fs::canonicalize(path).unwrap();
    let text = real.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        Some(rest) if cfg!(windows) => PathBuf::from(rest),
        _ => real,
    }
}

#[test]
// Native Windows is not supported in 3.0 (slopvac-8l4.18.8); its cwd canonicalisation differs.
#[cfg_attr(windows, ignore = "native Windows is a 3.x feature (slopvac-8l4.18.8)")]
fn a_directory_that_is_the_working_directory_is_shown_as_a_dot() {
    let w = World::new();
    let (code, doc) = w.json(&[], |c| {
        c.env("SLOPVAC_CACHE_DIR", resolved(&w.project()));
    });
    assert_eq!(code, 0);
    assert_eq!(doc["directories"]["cache"]["path"], ".");
    assert_eq!(doc["directories"]["cache"]["exists"], true);
}

#[test]
fn a_cached_version_that_is_not_semver_counts_as_unknown() {
    let w = World::with_updates();
    for garbage in ["not-a-version", "99", "v3.0.0", ""] {
        cache_entry(&w, garbage);
        let (code, doc) = w.json(&[], |_| {});
        assert_eq!(code, 0, "{garbage:?}");
        assert_eq!(doc["update"]["state"], "unknown", "{garbage:?}");
        assert_eq!(doc["update"]["latest"], Value::Null, "{garbage:?}");
        assert_eq!(doc["update"]["checked_at"], Value::Null, "{garbage:?}");
    }
}

/// A cargo-dist install receipt for `slopvac` in `dir/slopvac-receipt.json`.
fn write_receipt(dir: &Path, prefix: &Path) {
    fs::create_dir_all(dir).unwrap();
    fs::write(
        dir.join("slopvac-receipt.json"),
        json!({
            "binaries": ["slopvac"],
            "install_layout": "flat",
            "install_prefix": prefix,
            "provider": {"source": "cargo-dist", "version": "0.34.0"},
            "source": {"app_name": "slopvac", "name": "slopvac", "owner": "slopvac", "release_type": "github"},
            "version": "3.0.0",
        })
        .to_string(),
    )
    .unwrap();
}

/// The directory that holds the binary these tests run.
fn binary_dir() -> PathBuf {
    let exe = assert_cmd::cargo::cargo_bin("slopvac");
    fs::canonicalize(exe)
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

#[test]
fn an_installer_receipt_names_the_install_method_and_its_upgrade_command() {
    let w = World::new();
    let receipts = w.root.path().join("receipts");
    write_receipt(&receipts, &binary_dir());
    let (code, doc) = w.json(&[], |c| {
        c.env("AXOUPDATER_CONFIG_PATH", &receipts);
    });
    assert_eq!(code, 0);
    assert_eq!(doc["slopvac"]["install_method"], "installer");
    assert_eq!(doc["slopvac"]["upgrade_command"], "slopvac self update");
}

#[test]
fn a_receipt_for_another_location_leaves_the_method_unknown() {
    let w = World::new();
    let receipts = w.root.path().join("receipts");
    write_receipt(&receipts, &w.root.path().join("elsewhere"));
    let (_, doc) = w.json(&[], |c| {
        c.env("AXOUPDATER_CONFIG_PATH", &receipts);
    });
    assert_eq!(doc["slopvac"]["install_method"], "unknown");
    assert_eq!(doc["slopvac"]["upgrade_command"], Value::Null);
}

#[test]
fn the_text_report_gives_the_upgrade_command_when_an_update_is_cached() {
    let w = World::with_updates();
    let receipts = w.root.path().join("receipts");
    write_receipt(&receipts, &binary_dir());
    cache_entry(&w, "99.0.0");
    let out = w
        .doctor()
        .env("AXOUPDATER_CONFIG_PATH", &receipts)
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("installer"), "{text}");
    assert!(text.contains("slopvac self update"), "{text}");
    assert!(text.contains("99.0.0"), "{text}");
}

#[test]
fn heavy_the_text_report_points_a_cargo_install_at_the_releases_page_when_an_update_is_cached() {
    let w = World::with_updates();
    // A binary under `<CARGO_HOME>/bin` with no receipt is classed as a cargo install.
    let cargo_home = fs::canonicalize(w.root.path()).unwrap().join("cargo-home");
    let bin = cargo_home.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let exe = bin.join(assert_cmd::cargo::cargo_bin("slopvac").file_name().unwrap());
    fs::copy(assert_cmd::cargo::cargo_bin("slopvac"), &exe).unwrap();
    cache_entry(&w, "99.0.0");
    let out = w
        .doctor_with(Command::new(&exe))
        .env("CARGO_HOME", &cargo_home)
        .env_remove("AXOUPDATER_CONFIG_PATH")
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("(cargo)"), "{text}");
    assert!(
        text.contains(
            "update: 99.0.0 is available. See https://github.com/slopvac/slopvac/releases.\n"
        ),
        "{text}"
    );
}

/// Make a FIFO with no writer at `path`.
#[cfg(unix)]
fn fifo(path: &Path) {
    let status = std::process::Command::new("mkfifo")
        .arg(path)
        .status_fenced()
        .unwrap();
    assert!(status.success());
}

#[cfg(unix)]
#[test]
fn a_fifo_as_the_update_cache_does_not_hang_doctor() {
    let w = World::with_updates();
    fifo(&w.cache().join("update-check.json"));
    let (code, doc) = w.json(&[], |c| {
        c.timeout(std::time::Duration::from_secs(20));
    });
    assert_eq!(code, 0);
    assert_eq!(doc["update"]["state"], "unknown");
    assert_eq!(doc["update"]["latest"], Value::Null);
}

#[cfg(unix)]
#[test]
fn a_symlink_to_an_endless_device_as_the_update_cache_is_not_read() {
    let w = World::with_updates();
    std::os::unix::fs::symlink("/dev/zero", w.cache().join("update-check.json")).unwrap();
    let (code, doc) = w.json(&[], |c| {
        c.timeout(std::time::Duration::from_secs(20));
    });
    assert_eq!(code, 0);
    assert_eq!(doc["update"]["state"], "unknown");
}

#[test]
fn an_oversize_update_cache_is_reported_unknown() {
    let w = World::with_updates();
    let padding = "x".repeat(70 * 1024);
    fs::write(
        w.cache().join("update-check.json"),
        json!({"checked_at": 1u64, "latest": "99.0.0", "pad": padding}).to_string(),
    )
    .unwrap();
    let (_, doc) = w.json(&[], |_| {});
    assert_eq!(doc["update"]["state"], "unknown");
}

#[cfg(unix)]
#[test]
fn a_fifo_install_receipt_does_not_hang_doctor() {
    let w = World::new();
    let receipts = w.root.path().join("receipts");
    fs::create_dir_all(&receipts).unwrap();
    fifo(&receipts.join("slopvac-receipt.json"));
    let (code, doc) = w.json(&[], |c| {
        c.env("AXOUPDATER_CONFIG_PATH", &receipts)
            .timeout(std::time::Duration::from_secs(20));
    });
    assert_eq!(code, 0);
    assert_eq!(doc["slopvac"]["install_method"], "unknown");
}

#[test]
fn an_oversize_install_receipt_is_ignored() {
    let w = World::new();
    let receipts = w.root.path().join("receipts");
    write_receipt(&receipts, &binary_dir());
    let path = receipts.join("slopvac-receipt.json");
    let mut text = fs::read_to_string(&path).unwrap();
    text.insert_str(
        text.len() - 1,
        &format!(",\"pad\":\"{}\"", "x".repeat(80 * 1024)),
    );
    fs::write(&path, text).unwrap();
    let (_, doc) = w.json(&[], |c| {
        c.env("AXOUPDATER_CONFIG_PATH", &receipts);
    });
    assert_eq!(doc["slopvac"]["install_method"], "unknown");
}

/// Doctor reports the directories the shared resolver gives the plugin store and the trust store:
/// same location (found through the bytes planted there), same source, path redacted.
#[rstest::rstest]
#[case::absolute_xdg(false)]
#[case::relative_xdg_is_ignored(true)]
fn directories_are_the_ones_the_shared_resolver_gives(#[case] relative_xdg: bool) {
    use slopvac_fs::{DirKind, resolve_dir_with};
    let w = World::new();
    let xdg = |dir: &str| {
        if relative_xdg {
            format!("rel-{dir}")
        } else {
            w.root.path().join(dir).display().to_string()
        }
    };
    let vars = [
        ("HOME", w.home().display().to_string()),
        ("SLOPVAC_CACHE_DIR", w.cache().display().to_string()),
        ("XDG_DATA_HOME", xdg("xdg-data")),
        ("XDG_STATE_HOME", xdg("xdg-state")),
    ];
    let lookup = |name: &str| {
        vars.iter()
            .find(|(k, _)| *k == name)
            .map(|(_, v)| v.clone())
            .ok_or(std::env::VarError::NotPresent)
    };
    let kinds = [
        ("cache", DirKind::Cache),
        ("data", DirKind::Data),
        ("state", DirKind::State),
    ];
    for (i, (_, kind)) in kinds.iter().enumerate() {
        let want = resolve_dir_with(*kind, &lookup, &|| None).unwrap();
        fs::create_dir_all(&want.path).unwrap();
        fs::write(want.path.join("planted"), vec![0u8; 10 + i]).unwrap();
    }
    let mut cmd = w.doctor();
    cmd.args(["--format", "json"]);
    for (k, v) in &vars {
        cmd.env(k, v);
    }
    let doc: Value = serde_json::from_slice(&cmd.output().unwrap().stdout).unwrap();
    for (i, (name, kind)) in kinds.iter().enumerate() {
        let want = resolve_dir_with(*kind, &lookup, &|| None).unwrap();
        let got = &doc["directories"][*name];
        assert_eq!(got["source"], want.source, "{name}");
        assert_eq!(got["exists"], true, "{name}");
        assert_eq!(got["bytes"], 10 + i, "{name}");
        // Each directory is spelled from its source, so the three no longer print alike.
        let shown = match (want.source, *name) {
            ("SLOPVAC_CACHE_DIR", _) => "$SLOPVAC_CACHE_DIR".to_owned(),
            ("default", "data") => "~/.local/share/slopvac".to_owned(),
            ("default", _) => "~/.local/state/slopvac".to_owned(),
            (var, _) => format!("${var}/slopvac"),
        };
        assert_eq!(got["path"], shown, "{name}");
    }
}

#[rstest::rstest]
#[case::data("XDG_DATA_HOME", "data", ".local/share")]
#[case::state("XDG_STATE_HOME", "state", ".local/state")]
fn a_relative_xdg_value_falls_back_to_the_home_default(
    #[case] var: &str,
    #[case] name: &str,
    #[case] home_default: &str,
) {
    let w = World::new();
    let dir = w.home().join(home_default).join("slopvac");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("planted"), [0u8; 7]).unwrap();
    let (_, doc) = w.json(&[], |c| {
        c.env(var, "relative/dir");
    });
    let got = &doc["directories"][name];
    assert_eq!(got["source"], "default");
    assert_eq!(got["exists"], true);
    assert_eq!(got["bytes"], 7);
    assert_eq!(got["path"], format!("~/{home_default}/slopvac"));
}

mod compat {
    mod preserve {
        use super::super::*;

        /// Compat: cmd:doctor
        #[test]
        fn a_clean_project_reports_ok_with_the_documented_shape() {
            let w = World::new();
            let (code, doc) = w.json(&[], |_| {});
            assert_eq!(code, 0);
            assert_eq!(doc["schema_version"], 3);
            assert_eq!(doc["ok"], true);
            assert_eq!(doc["slopvac"]["version"], CURRENT);
            assert_eq!(doc["slopvac"]["install_method"], "unknown");
            assert_eq!(doc["platform"]["os"], std::env::consts::OS);
            assert_eq!(doc["platform"]["arch"], std::env::consts::ARCH);
            assert_eq!(doc["config"], json!({"ok": true, "sources": []}));
            assert_eq!(doc["plugins"]["lockfile"]["status"], "absent");
            assert_eq!(doc["plugins"]["items"], json!([]));
            assert_eq!(doc["trust"]["status"], "absent");
            assert_eq!(doc["offline"], json!({"effective": false, "sources": []}));
        }

        /// text and json both stay: the first text line names the version, install method and
        /// platform that the JSON report carries, and both formats exit the same way.
        /// Compat: opt:doctor:--format
        #[test]
        fn doctor_reports_the_same_facts_in_text_and_json() {
            let w = World::new();
            let (code, doc) = w.json(&[], |_| {});
            let text = w.doctor().args(["--format", "text"]).output().unwrap();
            assert_eq!(text.status.code(), Some(code));
            let stdout = String::from_utf8(text.stdout).unwrap();
            let first = format!(
                "slopvac {} ({}) on {}/{}",
                doc["slopvac"]["version"].as_str().unwrap(),
                doc["slopvac"]["install_method"].as_str().unwrap(),
                doc["platform"]["os"].as_str().unwrap(),
                doc["platform"]["arch"].as_str().unwrap(),
            );
            assert_eq!(stdout.lines().next(), Some(first.as_str()), "{stdout}");
            let alias = w.doctor().arg("--json").output().unwrap();
            let aliased: Value = serde_json::from_slice(&alias.stdout).unwrap();
            assert_eq!(aliased["slopvac"], doc["slopvac"]);
            assert_eq!(aliased["ok"], doc["ok"]);
        }

        /// Compat: opt:doctor:--config
        #[test]
        fn the_config_option_names_one_file_and_skips_discovery() {
            let w = World::new();
            w.write("slopvac.toml", "{{{ not toml");
            w.write("ci/other.toml", "schema_version = 3\n");
            let (code, doc) = w.json(&["--config", "ci/other.toml"], |_| {});
            assert_eq!(code, 0);
            assert_eq!(
                doc["config"]["sources"],
                json!([{"layer": "explicit", "file": "ci/other.toml", "status": "ok", "error": null}])
            );
        }
    }
}

/// Install the slopvac reviewer agent of `harness` in the project, with `model` or none.
fn install_reviewer(w: &World, harness: &str, model: Option<&str>) {
    slopvac_agents::setup::execute(&slopvac_agents::setup::Options {
        harness: Some(harness.into()),
        list: false,
        remove: false,
        check: false,
        root: w.project(),
        block: slopvac_agents::content::BlockKind::Standard,
        no_skill: true,
        agent: true,
        reviewer_model: model.map(Into::into),
    })
    .unwrap();
}

/// Each reviewer agent is listed with its model, and one without a model gets a warning that
/// leaves `ok` and the exit code alone.
#[test]
fn reviewer_agents_are_listed_and_one_without_a_model_is_a_warning() {
    let w = World::new();
    install_reviewer(&w, "claude", Some("opus"));
    install_reviewer(&w, "opencode", None);
    let (code, doc) = w.json(&[], |_| {});
    assert_eq!(code, 0);
    assert_eq!(doc["ok"], true);
    assert_eq!(
        doc["reviewers"],
        json!([
            {"harness": "claude", "file": ".claude/agents/slopvac-reviewer.md", "model_set": true, "model": "opus"},
            {"harness": "opencode", "file": ".opencode/agents/slopvac-reviewer.md", "model_set": false, "model": null},
        ])
    );
    let warnings = doc["warnings"].as_array().unwrap();
    let codes: Vec<&str> = warnings
        .iter()
        .map(|w| w["code"].as_str().unwrap())
        .filter(|c| *c != "revocation-list-missing")
        .collect();
    assert_eq!(codes, ["doctor-reviewer-model-unset"]);
}

/// A reviewer agent path that doctor cannot read, here a link, gets its own warning, and a
/// readable reviewer beside it keeps its entry and its warning.
#[cfg(unix)]
#[test]
fn an_unreadable_reviewer_agent_is_a_warning_and_hides_no_other_reviewer() {
    let w = World::new();
    install_reviewer(&w, "claude", Some("opus"));
    install_reviewer(&w, "opencode", None);
    let link = w.project().join(".claude/agents/slopvac-reviewer.md");
    let target = w.project().join("elsewhere.md");
    fs::rename(&link, &target).unwrap();
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let (code, doc) = w.json(&[], |_| {});
    assert_eq!(code, 0, "{doc}");
    assert_eq!(
        doc["reviewers"],
        json!([
            {"harness": "opencode", "file": ".opencode/agents/slopvac-reviewer.md", "model_set": false, "model": null},
        ])
    );
    let reviewer_warnings: Vec<(&str, &str)> = doc["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| (w["code"].as_str().unwrap(), w["message"].as_str().unwrap()))
        .filter(|(c, _)| c.starts_with("doctor-reviewer"))
        .collect();
    assert_eq!(
        reviewer_warnings,
        [
            (
                "doctor-reviewer-model-unset",
                "the opencode reviewer agent .opencode/agents/slopvac-reviewer.md sets no model, so the harness picks one",
            ),
            (
                "doctor-reviewer-unreadable",
                "the claude reviewer agent .claude/agents/slopvac-reviewer.md cannot be read, so doctor does not check its model",
            ),
        ]
    );
}

/// A project with no reviewer agent has no reviewers section and no reviewer warning. This is a
/// negative control beside the listing tests above, which prove the section itself.
#[test]
fn a_project_without_reviewer_agents_has_no_reviewers_or_reviewer_warning() {
    let w = World::new();
    let (_, doc) = w.json(&[], |_| {});
    assert!(doc.get("reviewers").is_none(), "{doc}");
    let reviewer_warnings = doc["warnings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|w| w["code"] == "doctor-reviewer-model-unset")
        .count();
    assert_eq!(reviewer_warnings, 0, "{doc}");
}

/// Doctor reports the revocation list cache in the state directory: no cache is `absent` with a
/// warning, and a cache that does not verify is `invalid` and fails the check. That no fetch
/// happens is shown by the code: the probe reads the cache only (`doctor::revocation`).
#[test]
fn the_revocation_list_cache_state_is_reported_from_the_state_directory() {
    let w = World::new();
    let (code, doc) = w.json(&[], |c| w.place_dirs(c));
    assert_eq!(code, 0);
    assert_eq!(doc["revocations"]["status"], "absent");
    assert_eq!(doc["warnings"][0]["code"], "revocation-list-missing");

    fs::create_dir_all(w.state_root()).unwrap();
    fs::write(
        w.state_root().join("revocations.json"),
        "{\"schema_version\":1}",
    )
    .unwrap();
    let (code, doc) = w.json(&[], |c| w.place_dirs(c));
    assert_eq!(code, 2);
    assert_eq!(doc["ok"], false);
    assert_eq!(doc["revocations"]["status"], "invalid");
    assert_eq!(doc["revocations"]["issued"], Value::Null);
}

/// A FIFO where the cache belongs is refused at the open, so doctor does not wait for a
/// writer. A hang is caught by the nextest slow-timeout of the suite; the swap of the path
/// after the open is covered in `doctor::revocation`.
#[cfg(unix)]
#[test]
fn a_fifo_revocation_cache_does_not_hang_doctor() {
    let w = World::new();
    fs::create_dir_all(w.state_root()).unwrap();
    fifo(&w.state_root().join("revocations.json"));
    let (code, doc) = w.json(&[], |c| w.place_dirs(c));
    assert_eq!(code, 2);
    assert_eq!(doc["revocations"]["status"], "invalid");
}

/// A budget that refuses a repeat of a file that already loaded keeps that file listed as
/// `ok`: only a target the load never reached is left out.
#[test]
fn a_refused_repeat_of_a_loaded_file_keeps_that_file_listed() {
    let w = World::new();
    let entries = vec!["\"base.toml\""; slopvac_config::MAX_EXTENDS_FILES + 1].join(", ");
    w.write(
        "slopvac.toml",
        &format!("schema_version = 3\nextends = [{entries}]\n"),
    );
    w.write("base.toml", "schema_version = 3\n");
    let (code, doc) = w.json(&[], |_| {});
    assert_eq!(code, 2);
    let sources = doc["config"]["sources"].as_array().unwrap();
    let shown: Vec<(&str, &str)> = sources
        .iter()
        .map(|s| (s["file"].as_str().unwrap(), s["status"].as_str().unwrap()))
        .collect();
    assert_eq!(shown, [("slopvac.toml", "invalid"), ("base.toml", "ok")]);
    assert_eq!(sources[0]["code"], "config-budget-exceeded");
}
