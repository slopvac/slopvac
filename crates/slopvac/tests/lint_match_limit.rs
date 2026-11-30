//! A rule that reaches the PCRE2 match limit in a `slopvac lint` run, through the installed
//! binary (threat model, TM-55). The run is incomplete: it exits 2, it never reports a pass,
//! and its diagnostic names the rule that hit the limit.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use std::fs;
use std::path::Path;

use serde_json::Value;
use snapbox::cmd::{Command, cargo_bin};

/// The qualified id of the plugin rule that hits the limit.
const RULE_ID: &str = "acme:limits.backtrack";

/// A category with one rule, `^(a|aa)+$`. On a run of `a`s that ends in `b`, the alternation
/// can split the run in about 2^40 ways before it fails, far past the policy match limit.
const CATEGORY: &str = r#"{"schema_version":3,"id":"limits","title":"T","description":"D","rules":[{"id":"backtrack","name":"N","message":"Found {match}.","severity":"warning","match":{"kind":"pattern","pattern":"^(a|aa)+$"},"citation":{"source":"s"}}]}"#;

/// `slopvac` in `project`, with per-user directories under `home` and no ambient settings.
fn slopvac(project: &Path, home: &Path) -> Command {
    let mut cmd = Command::new(cargo_bin!("slopvac"));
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
    cmd.current_dir(project)
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env("NO_COLOR", "1")
        .env("HOME", home)
        .env("XDG_CACHE_HOME", home.join("cache"))
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_DATA_HOME", home.join("data"))
        .env("XDG_STATE_HOME", home.join("state"))
}

/// Put data plugin `acme`, which provides [`CATEGORY`], in `project` as the directory
/// `plugins/acme`, lock it by its tree hash, list it in the config and sync it, which uses it
/// in place.
fn install_plugin(project: &Path, home: &Path) {
    let dir = project.join("plugins/acme");
    fs::create_dir_all(dir.join("categories")).unwrap();
    fs::write(
        dir.join("slopvac-plugin.toml"),
        "schema_version = 3\nid = \"acme\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
         kind = \"data\"\n\n[provides]\ncategories = [\"categories/limits.json\"]\n",
    )
    .unwrap();
    fs::write(dir.join("categories/limits.json"), CATEGORY).unwrap();
    let digest = slopvac_plugins::extract::tree_hash(&dir).unwrap();
    fs::write(
        project.join("slopvac.toml"),
        "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nsource = \"plugins/acme\"\n",
    )
    .unwrap();
    fs::create_dir_all(project.join(".slopvac")).unwrap();
    fs::write(
        project.join(".slopvac/plugins.lock"),
        format!(
            "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nkind = \"data\"\n\
             version = \"1.0.0\"\nslopvac_api = 1\nsource = \"plugins/acme\"\n\
             digest = \"{digest}\"\n"
        ),
    )
    .unwrap();
    slopvac(project, home)
        .args(["--offline", "plugins", "sync"])
        .assert()
        .success();
}

#[test]
fn a_rule_that_hits_the_match_limit_exits_2_names_the_rule_and_does_not_pass() {
    let sandbox = tempfile::tempdir().unwrap();
    let project = sandbox.path().join("project");
    let home = sandbox.path().join("home");
    fs::create_dir_all(&project).unwrap();
    install_plugin(&project, &home);
    fs::write(project.join("doc.md"), format!("{}b\n", "a".repeat(64))).unwrap();

    let run = slopvac(&project, &home)
        .args(["lint", "--format", "json", "doc.md"])
        .assert();
    let output = run.get_output();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    let report: Value = serde_json::from_slice(&output.stdout).unwrap_or(Value::Null);

    assert_eq!(output.status.code(), Some(2), "{stderr}\n{report}");
    assert!(
        stderr
            .lines()
            .any(|line| line.starts_with("error[lint-failed]: ") && line.contains(RULE_ID)),
        "no lint-failed diagnostic names {RULE_ID}: {stderr}"
    );
    assert_ne!(report["summary"]["passed"], Value::Bool(true), "{report}");
}
