//! Conformance tests V3, V7 and V8 (policies.md section 4): unknown keys, the 2.x config
//! refusal and the removed 2.x surfaces, through the installed binary. The version-gate test
//! below runs the binary from a directory laid out like each install channel and checks the
//! upgrade command in the refusal.
//!
//! Each test runs the built binary with an isolated home and cache directory, the update check
//! off, and no colour, logging or CI variable.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

mod stderr_mode;

use assert_cmd::Command;
use std::fs;
use std::path::Path;

fn slopvac(dir: &Path) -> Command {
    slopvac_at(&assert_cmd::cargo::cargo_bin("slopvac"), dir)
}

/// The binary at `program`, in the same isolated environment.
fn slopvac_at(program: &Path, dir: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.current_dir(dir)
        .env("HOME", dir)
        .env("SLOPVAC_CACHE_DIR", dir.join("cache"))
        .env("XDG_CACHE_HOME", dir.join("xdg-cache"))
        .env("XDG_DATA_HOME", dir.join("xdg-data"))
        .env("XDG_STATE_HOME", dir.join("xdg-state"))
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env("NO_COLOR", "1");
    for var in [
        "SLOPVAC_OFFLINE",
        "SLOPVAC_LOG",
        "FORCE_COLOR",
        "CLICOLOR_FORCE",
    ] {
        cmd.env_remove(var);
    }
    for var in stderr_mode::TERMINAL_STDERR {
        cmd.env_remove(var);
    }
    cmd
}

/// A project with the given `slopvac.toml` and a document that has findings.
fn project(config: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(dir.path().join("slopvac.toml"), config).expect("config");
    fs::write(
        dir.path().join("doc.md"),
        "# Title\n\nWe leverage the tools.\n",
    )
    .expect("doc");
    dir
}

fn stderr(out: &std::process::Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

mod conformance {
    use super::*;
    use rstest::rstest;

    /// The root of the repository.
    fn repo() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    /// Conformance: V2
    ///
    /// The refusal names the code, the version found and the version this build reads, and
    /// carries the upgrade command of the install channel. The binary runs from a copy placed
    /// as that channel places it, so the channel detection sees it; a build with no channel
    /// (an unknown or cargo install) has no command and says `upgrade slopvac`.
    #[rstest]
    #[case::config("slopvac.toml", "schema_version = 4\n")]
    fn an_artifact_above_the_supported_range_is_refused_with_its_versions(
        #[case] name: &str,
        #[case] body: &str,
    ) {
        let dir = project("schema_version = 3\n");
        fs::write(dir.path().join(name), body).expect("artifact");
        let out = slopvac(dir.path())
            .args(["validate", name])
            .output()
            .expect("run");
        let shown = stderr(&out) + &String::from_utf8_lossy(&out.stdout);
        assert!(matches!(out.status.code(), Some(1 | 2)), "{shown}");
        assert!(
            shown.contains("error[config-unsupported-version]"),
            "{shown}"
        );
        assert!(shown.contains("`schema_version = 4`"), "{shown}");
        assert!(shown.contains("this build reads version 3"), "{shown}");
        assert!(shown.contains("help: upgrade slopvac"), "{shown}");
        // A lint run stops on the same refusal with exit 2.
        let lint = slopvac(dir.path())
            .args(["lint", "doc.md"])
            .output()
            .expect("run");
        assert_eq!(lint.status.code(), Some(2));
        assert!(stderr(&lint).contains("error[config-unsupported-version]"));
    }

    /// Conformance: V2
    #[rstest]
    #[case::homebrew("Cellar/slopvac/3.0.0/bin", "brew upgrade slopvac/tap/slopvac")]
    #[case::mise("mise/installs/slopvac/3.0.0/bin", "mise upgrade slopvac")]
    #[case::uv_tool("uv/tools/slopvac/bin", "uv tool upgrade slopvac")]
    #[case::uvx("cache/archive-v0/abc/bin", "uvx slopvac@latest")]
    #[case::pip_venv("venv/bin", "python -m pip install --upgrade slopvac")]
    fn the_refusal_prints_the_upgrade_command_of_the_install_channel(
        #[case] layout: &str,
        #[case] command: &str,
    ) {
        let dir = project("schema_version = 4\n");
        let bin_dir = dir.path().join("install").join(layout);
        fs::create_dir_all(&bin_dir).expect("bin dir");
        if layout.starts_with("venv") {
            fs::write(dir.path().join("install/venv/pyvenv.cfg"), "").expect("pyvenv.cfg");
        }
        let exe = bin_dir.join("slopvac");
        fs::copy(assert_cmd::cargo::cargo_bin("slopvac"), &exe).expect("copy binary");
        let out = slopvac_at(&exe, dir.path())
            .args(["lint", "doc.md"])
            .output()
            .expect("run");
        assert_eq!(out.status.code(), Some(2));
        assert!(
            stderr(&out).contains(&format!("help: upgrade slopvac with `{command}`")),
            "{}",
            stderr(&out)
        );
    }

    /// Conformance: V3
    #[test]
    fn an_unknown_key_fails_with_file_line_and_column_and_an_x_key_passes() {
        let dir = project("schema_version = 3\nbogus = 1\n");
        let out = slopvac(dir.path())
            .args(["lint", "doc.md"])
            .output()
            .expect("run");
        assert_eq!(out.status.code(), Some(2));
        let shown = stderr(&out);
        assert!(
            shown.contains("error[config-unknown-key]: unknown key `bogus`"),
            "{shown}"
        );
        assert!(shown.contains("--> slopvac.toml:2:1"), "{shown}");

        let dir = project("schema_version = 3\nx-note = \"kept by a tool\"\n\n[x-tool]\nkey = 1\n");
        let out = slopvac(dir.path())
            .args(["lint", "doc.md"])
            .output()
            .expect("run");
        let shown = stderr(&out);
        assert!(!shown.contains("config-unknown-key"), "{shown}");
        assert_eq!(out.status.code(), Some(1), "{shown}");
    }

    /// Conformance: V7
    #[rstest]
    #[case::no_version("locale = \"en-US\"\n")]
    #[case::version_2("schema_version = 2\n")]
    fn a_2x_config_exits_2_points_to_migrate_and_lints_nothing(#[case] config: &str) {
        let dir = project(config);
        let out = slopvac(dir.path())
            .args(["lint", "--format", "json", "doc.md"])
            .output()
            .expect("run");
        let shown = stderr(&out);
        assert_eq!(out.status.code(), Some(2), "{shown}");
        assert!(shown.contains("error[config-legacy-version]"), "{shown}");
        assert!(shown.contains("slopvac.toml"), "{shown}");
        assert!(shown.contains("slopvac migrate"), "{shown}");
        let report: serde_json::Value =
            serde_json::from_slice(&out.stdout).expect("a JSON report on stdout");
        assert_eq!(
            report["documents"],
            serde_json::json!([]),
            "nothing is linted"
        );
        assert_eq!(report["summary"]["findings"], 0);
    }

    /// Every `opt:<command>:<flag>` row of the compatibility matrix with the disposition
    /// `remove`, as `(command, flag)`.
    fn removed_options() -> Vec<(String, String)> {
        let matrix = fs::read_to_string(repo().join("docs/contract/compat/matrix.md"))
            .expect("the compatibility matrix");
        matrix
            .lines()
            .filter_map(|line| {
                let id = line.strip_prefix("| `opt:")?;
                let (id, rest) = id.split_once("` | ")?;
                rest.starts_with("remove |").then_some(id)
            })
            .filter_map(|id| {
                let (command, flag) = id.split_once(':')?;
                Some((command.to_owned(), flag.to_owned()))
            })
            .collect()
    }

    /// Arguments that make `command` run cleanly, so that a refusal can come only from the
    /// removed option. `None` for a 2.x command that 3.0 no longer has.
    fn valid_argv(command: &str) -> Option<&'static [&'static str]> {
        match command {
            "lint" => Some(&["doc.md"]),
            "explain" => Some(&["core:terms.casing"]),
            "doctor" | "init" | "prime" | "reference" | "rules" => Some(&[]),
            _ => None,
        }
    }

    #[test]
    fn each_removed_2x_option_fails_with_an_error_and_exit_2() {
        let rows = removed_options();
        assert!(
            rows.len() >= 20,
            "the matrix lists too few removed options: {rows:?}"
        );
        let mut checked = 0;
        for (command, flag) in rows {
            let dir = project("schema_version = 3\n");
            let Some(argv) = valid_argv(&command) else {
                // A removed 2.x command: 3.0 reads the word as a lint path, so the command and
                // its options are gone together.
                let help = slopvac(dir.path())
                    .args([command.as_str(), "--help"])
                    .output()
                    .expect("run");
                let help = String::from_utf8_lossy(&help.stdout);
                assert!(
                    help.contains("Usage: slopvac lint "),
                    "{command} is a 3.0 command; give it valid arguments here: {help}"
                );
                continue;
            };
            // The control: the same arguments without the option are not refused.
            let control = slopvac(dir.path())
                .arg(command.as_str())
                .args(argv)
                .output()
                .expect("run");
            assert!(
                matches!(control.status.code(), Some(0 | 1)),
                "{command} {argv:?}: {}",
                stderr(&control)
            );
            let out = slopvac(dir.path())
                .arg(command.as_str())
                .args(argv)
                .arg(flag.as_str())
                .output()
                .expect("run");
            let shown = stderr(&out);
            assert_eq!(out.status.code(), Some(2), "{command} {flag}: {shown}");
            assert!(
                shown.starts_with(&format!("error[removed-option]: {flag} is removed in 3.0")),
                "{command} {flag}: {shown}"
            );
            checked += 1;
        }
        assert!(
            checked >= 10,
            "only {checked} options reached a 3.0 command"
        );
    }

    #[test]
    fn the_removed_hook_ids_are_gone_and_no_flag_emits_the_2x_json() {
        let hooks = fs::read_to_string(repo().join(".pre-commit-hooks.yaml")).expect("hooks");
        for id in ["slopvac-no-vale", "slopvac-strict"] {
            assert!(
                !hooks.contains(&format!("id: {id}")),
                "hook {id} still exists"
            );
        }
        let dir = project("schema_version = 3\n");
        let out = slopvac(dir.path())
            .args(["lint", "--json", "doc.md"])
            .output()
            .expect("run");
        let report: serde_json::Value = serde_json::from_slice(&out.stdout).expect("json");
        assert_eq!(report["schema_version"], 3);
        let help = slopvac(dir.path())
            .args(["lint", "--help"])
            .output()
            .expect("run");
        let help = String::from_utf8_lossy(&help.stdout).to_lowercase();
        for flag in ["--json2", "--json-v2", "--legacy", "--v2", "--format-v2"] {
            assert!(!help.contains(flag), "{flag}");
        }
    }
}
