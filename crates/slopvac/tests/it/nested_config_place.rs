//! A route setting that a nested config holds is refused at the place of that config, relative to
//! the project root, in the JSON report and on standard error alike (config.md, sections 1.3.4
//! and 1.4). The run lints from the project root, whose own config is valid; `b/slopvac.toml`
//! holds the invalid setting on line 4.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use std::fs;
use std::path::{Path, PathBuf};

use rstest::rstest;
use serde_json::Value;
use snapbox::cmd::{Command, cargo_bin};

/// A project at `<root>/project`, a repository with a one-line root config, `a/x.md` and
/// `b/y.md`, and `<dir>/slopvac.toml` with the table `setting` after two lines, so the table's
/// first key is on line 4.
fn project(root: &Path, dir: &str, setting: &str) -> PathBuf {
    let project = root.join("project");
    for sub in [".git", "a", "b"] {
        fs::create_dir_all(project.join(sub)).unwrap();
    }
    fs::write(project.join("slopvac.toml"), "schema_version = 3\n").unwrap();
    fs::write(
        project.join(dir).join("slopvac.toml"),
        format!("schema_version = 3\n\n{setting}"),
    )
    .unwrap();
    fs::write(project.join("a/x.md"), "# Title\n\nThe cat sat.\n").unwrap();
    fs::write(project.join("b/y.md"), "# Title\n\nThe dog sat.\n").unwrap();
    project
}

/// `slopvac lint --format json a/x.md b/y.md` in `project`, with `HOME` and each XDG directory
/// below `root`: the exit code, the report and standard error.
fn lint(root: &Path, project: &Path) -> (Option<i32>, Value, String) {
    let home = root.join("home");
    let mut cmd = Command::new(cargo_bin!("slopvac"))
        .current_dir(project)
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1");
    for (name, path) in [
        ("HOME", home.clone()),
        ("XDG_CACHE_HOME", home.join("cache")),
        ("XDG_CONFIG_HOME", home.join("config")),
        ("XDG_DATA_HOME", home.join("data")),
        ("XDG_STATE_HOME", home.join("state")),
    ] {
        assert!(path.starts_with(root), "{name} is outside the test's root");
        cmd = cmd.env(name, path);
    }
    for var in [
        "SLOPVAC_OFFLINE",
        "SLOPVAC_LOG",
        "SLOPVAC_CACHE_DIR",
        "SLOPVAC_TRUST",
    ] {
        cmd = cmd.env_remove(var);
    }
    let out = cmd
        .args(["--offline", "lint", "--format", "json", "a/x.md", "b/y.md"])
        .output()
        .unwrap();
    let report = serde_json::from_slice(&out.stdout).expect("a JSON report");
    (
        out.status.code(),
        report,
        String::from_utf8(out.stderr).unwrap(),
    )
}

/// Each route check of a nested config, and the root config as the control, whose place was
/// right before.
#[rstest]
#[case::format_unclaimed(
    "config-format-unclaimed",
    "[formats]\ndocx = \"core:diagrams\"\n",
    "b",
    "b/slopvac.toml:4:1: "
)]
#[case::hook_unclaimed(
    "config-hook-unclaimed",
    "[hooks]\ntaggers = [\"zz:h\"]\n",
    "b",
    "b/slopvac.toml:4:1: "
)]
#[case::hook_options_invalid(
    "config-hook-options-invalid",
    "[hooks.options.\"zz:h\"]\nk = 1\n",
    "b",
    "b/slopvac.toml:4:1: "
)]
#[case::root_config(
    "config-format-unclaimed",
    "[formats]\ndocx = \"core:diagrams\"\n",
    ".",
    "slopvac.toml:4:1: "
)]
fn a_route_setting_in_a_nested_config_is_refused_at_that_config(
    #[case] code: &str,
    #[case] setting: &str,
    #[case] dir: &str,
    #[case] place: &str,
) {
    let root = tempfile::tempdir().unwrap();
    let project = project(root.path(), dir, setting);

    let (exit, report, stderr) = lint(root.path(), &project);

    assert_eq!(exit, Some(2), "{stderr}");
    let notice = report["notices"]
        .as_array()
        .expect("notices")
        .iter()
        .find(|n| n["code"] == code)
        .unwrap_or_else(|| panic!("no {code} notice: {report}"));
    let message = notice["message"].as_str().expect("a message");
    assert!(message.starts_with(place), "{message}");
    assert!(
        stderr.contains(&format!("error[{code}]: {place}")),
        "{stderr}"
    );
}
