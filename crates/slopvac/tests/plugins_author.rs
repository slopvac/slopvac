//! `slopvac plugins new`, `validate` and `test` through the installed binary: the files that
//! `new` writes, the exit codes of each command and the codes of their refusals
//! (plugins.md, section 8).
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use assert_cmd::Command;
use predicates::prelude::*;
use std::fs;
use std::path::{Path, PathBuf};

/// A working directory and per-user directories that belong to one test.
struct Sandbox {
    dir: tempfile::TempDir,
}

impl Sandbox {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::create_dir_all(dir.path().join("work")).unwrap();
        Self { dir }
    }

    fn work(&self) -> PathBuf {
        self.dir.path().join("work")
    }

    fn plugins(&self, args: &[&str]) -> assert_cmd::assert::Assert {
        let home = self.dir.path().join("home");
        let mut cmd = Command::cargo_bin("slopvac").expect("binary builds");
        cmd.current_dir(self.work())
            .env("SLOPVAC_NO_UPDATE_CHECK", "1")
            .env("HOME", &home)
            .env("XDG_CACHE_HOME", home.join("cache"))
            .env("XDG_CONFIG_HOME", home.join("config"))
            .env("XDG_DATA_HOME", home.join("data"))
            .env("XDG_STATE_HOME", home.join("state"))
            .env("NO_COLOR", "1");
        for var in ["SLOPVAC_OFFLINE", "SLOPVAC_LOG", "SLOPVAC_TRUST", "CI"] {
            cmd.env_remove(var);
        }
        cmd.arg("plugins").args(args).assert()
    }

    /// A plugin `acme` at `work/acme` made by `plugins new`.
    fn new_plugin(&self) -> PathBuf {
        self.plugins(&["new", "acme"]).success();
        self.work().join("acme")
    }
}

/// The category file that `plugins new` writes.
fn category(plugin: &Path) -> PathBuf {
    plugin.join("categories/words.json")
}

/// Replace `from` with `to` in the file at `path`.
fn edit(path: &Path, from: &str, to: &str) {
    let text = fs::read_to_string(path).unwrap();
    assert!(text.contains(from), "{} lacks {from:?}", path.display());
    fs::write(path, text.replacen(from, to, 1)).unwrap();
}

#[test]
fn a_new_plugin_validates_and_its_tests_pass() {
    let sandbox = Sandbox::new();
    sandbox
        .plugins(&["new", "acme"])
        .code(0)
        .stdout(predicate::str::contains("wrote acme/slopvac-plugin.toml"))
        .stdout(predicate::str::contains("next: slopvac plugins test acme"));
    let plugin = sandbox.work().join("acme");
    let manifest = fs::read_to_string(plugin.join("slopvac-plugin.toml")).unwrap();
    assert!(manifest.contains("id = \"acme\""), "{manifest}");
    assert!(manifest.contains("kind = \"data\""), "{manifest}");
    assert!(plugin.join("CHANGELOG.md").is_file());
    sandbox
        .plugins(&["validate", "acme"])
        .code(0)
        .stdout("acme 0.1.0 (data) is valid; rules: 1.\n");
    sandbox.plugins(&["test", "acme"]).code(0);
}

#[test]
fn validate_and_test_default_to_the_working_directory() {
    let sandbox = Sandbox::new();
    sandbox.plugins(&["new", "here", "--dir", "."]).code(0);
    assert!(sandbox.work().join("slopvac-plugin.toml").is_file());
    sandbox.plugins(&["validate"]).code(0);
    sandbox.plugins(&["test"]).code(0);
}

#[test]
fn new_refuses_a_directory_that_holds_files_and_writes_nothing() {
    let sandbox = Sandbox::new();
    let target = sandbox.work().join("acme");
    fs::create_dir_all(&target).unwrap();
    fs::write(target.join("notes.md"), "mine\n").unwrap();
    sandbox
        .plugins(&["new", "acme"])
        .code(2)
        .stderr(predicate::str::starts_with("error[plugin-dir-exists]: "));
    let names: Vec<_> = fs::read_dir(&target)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, ["notes.md"]);
}

#[rstest::rstest]
#[case::reserved(&["new", "core"], "plugin-id-invalid")]
#[case::not_a_slug(&["new", "Acme"], "plugin-id-invalid")]
#[case::code_kind(&["new", "acme", "--kind", "code"], "plugin-kind-unsupported")]
fn new_refuses_what_it_cannot_create(#[case] args: &[&str], #[case] code: &str) {
    let sandbox = Sandbox::new();
    sandbox
        .plugins(args)
        .code(2)
        .stderr(predicate::str::starts_with(format!("error[{code}]: ")));
    assert_eq!(fs::read_dir(sandbox.work()).unwrap().count(), 0);
}

#[rstest::rstest]
#[case::validate("validate")]
#[case::test("test")]
fn a_missing_directory_cannot_be_checked(#[case] command: &str) {
    let sandbox = Sandbox::new();
    sandbox
        .plugins(&[command, "absent"])
        .code(2)
        .stderr(predicate::str::starts_with(
            "error[plugin-dir-unreadable]: ",
        ));
}

#[test]
fn validate_exits_1_for_a_plugin_whose_manifest_breaks_the_contract() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin();
    // A code plugin needs a `[plugin]` table (K3).
    edit(
        &plugin.join("slopvac-plugin.toml"),
        "kind = \"data\"",
        "kind = \"code\"",
    );
    sandbox
        .plugins(&["validate", "acme"])
        .code(1)
        .stdout(predicate::str::starts_with("error[").and(predicate::str::contains("acme: ")));
}

#[test]
fn validate_exits_1_for_a_rule_that_takes_the_id_of_a_core_rule() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin();
    let file = category(&plugin);
    edit(&file, "\"id\": \"words\"", "\"id\": \"ai-residue\"");
    edit(&file, "\"id\": \"utilize\"", "\"id\": \"chat-leakage\"");
    sandbox
        .plugins(&["validate", "acme"])
        .code(1)
        .stdout(predicate::str::starts_with(
            "error[plugin-rule-id-collision]: ",
        ));
}

#[test]
fn test_refuses_a_plugin_that_does_not_load_with_exit_2() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin();
    edit(
        &plugin.join("slopvac-plugin.toml"),
        "kind = \"data\"",
        "kind = \"code\"",
    );
    sandbox
        .plugins(&["test", "acme"])
        .code(2)
        .stderr(predicate::str::starts_with("error["));
}

#[test]
fn test_exits_1_when_a_case_fails() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin();
    edit(&category(&plugin), "\"want\": 1", "\"want\": 2");
    sandbox.plugins(&["test", "acme"]).code(1);
}

#[test]
fn test_exits_2_for_a_rule_with_nothing_to_check() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin();
    let file = category(&plugin);
    let text = fs::read_to_string(&file).unwrap();
    let mut value: serde_json::Value = serde_json::from_str(&text).unwrap();
    let rule = &mut value["rules"][0];
    rule.as_object_mut().unwrap().remove("cases");
    rule.as_object_mut().unwrap().remove("examples");
    fs::write(&file, serde_json::to_string(&value).unwrap()).unwrap();
    sandbox
        .plugins(&["test", "acme"])
        .code(2)
        .stdout(predicate::str::contains("cases-rule-unchecked"));
}
