//! The lint report and `--explain-config` label each config file the same way, and two
//! external files that share a name get two labels (config.md, section 1.4.1).
#![cfg(unix)]
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use std::fs;
use std::path::Path;

use serde_json::Value;
use snapbox::cmd::{Command, cargo_bin};

fn json(dir: &Path, extra: &[&str]) -> Value {
    let out = Command::new(cargo_bin!("slopvac"))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir)
        .args(["lint", "--format", "json"])
        .args(extra)
        .arg("a.md")
        .output()
        .unwrap();
    serde_json::from_slice(&out.stdout).unwrap()
}

/// `work/slopvac.toml` extends `base.toml` of two sibling directories.
fn fixture() -> (tempfile::TempDir, std::path::PathBuf) {
    let guard = tempfile::tempdir().unwrap();
    let work = guard.path().join("work");
    for dir in ["work", "x", "y"] {
        fs::create_dir(guard.path().join(dir)).unwrap();
    }
    for dir in ["x", "y"] {
        fs::write(
            guard.path().join(dir).join("base.toml"),
            "schema_version = 3\n",
        )
        .unwrap();
    }
    fs::write(
        work.join("slopvac.toml"),
        "schema_version = 3\nextends = [\"../x/base.toml\", \"../y/base.toml\"]\n",
    )
    .unwrap();
    fs::write(work.join("a.md"), "# Title\n\nThe cat sat on the mat.\n").unwrap();
    (guard, work)
}

fn files(sources: &Value) -> Vec<&str> {
    sources
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|s| s["file"].as_str())
        .collect()
}

const WANT: [&str; 3] = [
    "<external>/base.toml",
    "<external>/2/base.toml",
    "slopvac.toml",
];

#[test]
fn the_lint_report_labels_external_parents_apart_and_without_dotdot() {
    let (_guard, work) = fixture();
    let report = json(&work, &[]);
    assert_eq!(files(&report["documents"][0]["config_sources"]), WANT);
}

#[test]
fn explain_config_uses_the_labels_of_the_lint_report() {
    let (_guard, work) = fixture();
    let explain = json(&work, &["--explain-config"]);
    assert_eq!(files(&explain["inputs"][0]["config_sources"]), WANT);
}
