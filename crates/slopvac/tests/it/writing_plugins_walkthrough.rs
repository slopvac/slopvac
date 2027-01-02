//! `examples/try-plugin.sh`, the walkthrough that `docs/guides/writing-plugins.md` embeds, run as
//! published in a project of the test.
#![cfg(unix)]
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use slopvac_fs::fork_fence::FencedCommand as _;
use std::fs;
use std::path::Path;
use std::process::{Command, Output};

/// A `sh` function in front of the built binary. `SLOPVAC_TRUST` grants the trust, so the
/// walkthrough's `plugins trust` step records nothing.
const RUN_WALKTHROUGH: &str = r#"
slopvac() { [ "$1 $2" = "plugins trust" ] || "$SLOPVAC_BIN" "$@"; }
. "$WALKTHROUGH"
"#;

/// `command` in `project`, with per-user directories under `home`.
fn isolated<'a>(command: &'a mut Command, project: &Path, home: &Path) -> &'a mut Command {
    for var in [
        "SLOPVAC_OFFLINE",
        "SLOPVAC_CACHE_DIR",
        "SLOPVAC_TRUST",
        "CI",
    ] {
        command.env_remove(var);
    }
    command
        .current_dir(project)
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env("HOME", home)
        .env("XDG_CACHE_HOME", home.join("cache"))
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_DATA_HOME", home.join("data"))
        .env("XDG_STATE_HOME", home.join("state"))
        .env("NO_COLOR", "1")
}

/// Run the walkthrough in a fresh project that holds `acme-style` and the file `name`, then
/// return the run and what `name` holds afterwards.
fn walk_through_a_project_that_holds(
    name: &str,
    text: &str,
) -> (tempfile::TempDir, Output, String) {
    let dir = tempfile::tempdir().expect("tempdir");
    let (project, home) = (dir.path().join("project"), dir.path().join("home"));
    fs::create_dir_all(&project).unwrap();
    let binary = snapbox::cmd::cargo_bin!("slopvac");
    let new = isolated(&mut Command::new(binary), &project, &home)
        .args(["plugins", "new", "acme-style"])
        .output_fenced()
        .unwrap();
    assert!(new.status.success(), "{new:?}");
    fs::write(project.join(name), text).unwrap();

    let trust = slopvac_plugins::trust::data_env_hash_in_place("acme-style", "acme-style");
    let run = isolated(&mut Command::new("sh"), &project, &home)
        .args(["-c", RUN_WALKTHROUGH])
        .env("SLOPVAC_BIN", binary)
        .env("SLOPVAC_TRUST", trust.to_string())
        .env(
            "WALKTHROUGH",
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/try-plugin.sh"),
        )
        .output_fenced()
        .unwrap();
    let after = fs::read_to_string(project.join(name)).unwrap();
    (dir, run, after)
}

#[test]
fn the_walkthrough_keeps_the_readme_and_reports_the_plugin_rule_on_its_sample() {
    let readme = "# Sentinel\r\n\r\nThe project's own README.";
    let (_dir, run, after) = walk_through_a_project_that_holds("README.md", readme);

    let stdout = String::from_utf8_lossy(&run.stdout);
    assert_eq!(run.status.code(), Some(0), "{run:?}");
    assert_eq!(after, readme);
    assert!(stdout.contains("acme-style-sample.md"), "{stdout}");
    assert!(stdout.contains("acme-style:words.utilize"), "{stdout}");
    assert!(
        stdout.contains("Use \"use\" instead of utilize."),
        "{stdout}"
    );
}

#[test]
fn the_walkthrough_stops_at_a_sample_file_that_exists() {
    let mine = "A document that happens to use the sample's name.\n";
    let (_dir, run, after) = walk_through_a_project_that_holds("acme-style-sample.md", mine);

    assert_eq!(run.status.code(), Some(1), "{run:?}");
    assert_eq!(after, mine);
    assert!(
        !String::from_utf8_lossy(&run.stdout).contains("acme-style:words.utilize"),
        "{run:?}"
    );
}
