//! Conformance tests V2, V3, V7 and V8 (policies.md section 4): unknown keys, the 2.x config
//! refusal, the newer-version refusal and the removed 2.x surfaces, through the installed binary.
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
    configure(Command::cargo_bin("slopvac").expect("binary builds"), dir)
}

/// The same isolated run for the binary at `program`.
fn slopvac_at(program: &Path, dir: &Path) -> Command {
    configure(Command::new(program), dir)
}

fn configure(mut cmd: Command, dir: &Path) -> Command {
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
    /// The refusal names the code, the version found, the version this build reads and the
    /// upgrade command of the install channel. Each channel runs a copy of the binary placed in
    /// the directory layout that channel leaves, so the channel detection sees that layout. A
    /// channel with no safe command points to the signed releases page.
    #[cfg(unix)]
    #[test]
    fn an_artifact_above_the_supported_range_names_the_upgrade_command_of_its_install_channel() {
        let channels: [(&str, &str, &str); 7] = [
            (
                "homebrew",
                "Cellar/slopvac/3.0.0/bin",
                "upgrade slopvac with `brew upgrade slopvac/tap/slopvac`",
            ),
            (
                "mise",
                "mise/installs/slopvac/3.0.0/bin",
                "upgrade slopvac with `mise upgrade slopvac`",
            ),
            (
                "uv tool",
                "uv/tools/slopvac/bin",
                "upgrade slopvac with `uv tool upgrade slopvac`",
            ),
            (
                "uvx",
                "uv/archive-v0/abc/bin",
                "upgrade slopvac with `uvx slopvac@latest`",
            ),
            (
                "pip",
                "venv/bin",
                "upgrade slopvac with `python -m pip install --upgrade slopvac`",
            ),
            (
                "installer",
                "home/.cargo/bin",
                "upgrade slopvac with `slopvac self update`",
            ),
            (
                "unknown",
                "elsewhere/bin",
                "download the latest slopvac release from https://github.com/slopvac/slopvac/releases",
            ),
        ];
        let program = Command::cargo_bin("slopvac")
            .expect("binary builds")
            .get_program()
            .to_owned();
        let dir = project("schema_version = 4\n");
        for (channel, layout, help) in channels {
            let bin_dir = dir.path().join("channels").join(channel).join(layout);
            fs::create_dir_all(&bin_dir).expect("layout");
            let exe = bin_dir.join("slopvac");
            fs::copy(&program, &exe).expect("copy the binary");
            if channel == "pip" {
                fs::write(bin_dir.join("../pyvenv.cfg"), "home = /usr/bin\n").expect("venv");
            }
            let mut cmd = slopvac_at(&exe, dir.path());
            if channel == "installer" {
                let config_home = dir.path().join("cfg");
                fs::create_dir_all(config_home.join("slopvac")).expect("receipt dir");
                let prefix = dir.path().join("channels/installer/home/.cargo");
                let receipt = format!(
                    r#"{{"install_prefix": {prefix:?}, "source": {{"app_name": "slopvac"}}}}"#,
                );
                fs::write(config_home.join("slopvac/slopvac-receipt.json"), receipt)
                    .expect("receipt");
                cmd.env("XDG_CONFIG_HOME", &config_home);
            }
            let out = cmd
                .env("CARGO_HOME", dir.path().join("no-cargo"))
                .args(["validate", "slopvac.toml"])
                .output()
                .expect("run");
            let shown = stderr(&out) + &String::from_utf8_lossy(&out.stdout);
            assert!(
                matches!(out.status.code(), Some(1 | 2)),
                "{channel}: {shown}"
            );
            assert!(
                shown.contains("error[config-unsupported-version]"),
                "{channel}: {shown}"
            );
            assert!(shown.contains("`schema_version = 4`"), "{channel}: {shown}");
            assert!(
                shown.contains("this build reads version 3"),
                "{channel}: {shown}"
            );
            assert!(
                shown.contains(&format!("help: {help}")),
                "{channel}: {shown}"
            );
        }
        // A lint run stops on the same refusal with exit 2.
        let lint = slopvac(dir.path())
            .args(["lint", "doc.md"])
            .output()
            .expect("run");
        assert_eq!(lint.status.code(), Some(2));
        assert!(stderr(&lint).contains("error[config-unsupported-version]"));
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

    /// Conformance: V8
    #[test]
    fn each_removed_2x_option_fails_with_an_error_and_exit_2() {
        let rows = removed_options();
        assert!(
            rows.len() >= 20,
            "the matrix lists too few removed options: {rows:?}"
        );
        let mut checked = 0;
        let mut removed_command_checked = 0;
        for (command, flag) in rows {
            let dir = project("schema_version = 3\n");
            let Some(argv) = valid_argv(&command) else {
                // A removed 2.x command: 3.0 reads the word as a lint path, so the command is
                // gone and its options must fail the same way. The next test covers the same
                // word followed by a lint target.
                let control = slopvac(dir.path())
                    .arg(command.as_str())
                    .output()
                    .expect("run");
                assert!(
                    !stderr(&control).contains("removed-option"),
                    "{command}: {}",
                    stderr(&control)
                );
                let out = slopvac(dir.path())
                    .arg(command.as_str())
                    .arg(flag.as_str())
                    .output()
                    .expect("run");
                let shown = stderr(&out);
                assert_eq!(out.status.code(), Some(2), "{command} {flag}: {shown}");
                assert!(
                    shown.starts_with(&format!("error[removed-option]: {flag} is removed in 3.0")),
                    "{command} {flag}: {shown}"
                );
                removed_command_checked += 1;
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
        assert!(
            removed_command_checked >= 8,
            "only {removed_command_checked} options of removed commands were refused"
        );
    }

    /// `slopvac <args>` in `dir`, through snapbox, with the isolated home and cache.
    fn run_snapbox(dir: &Path, args: &[&str]) -> std::process::Output {
        snapbox::cmd::Command::new(snapbox::cmd::cargo_bin!("slopvac"))
            .current_dir(dir)
            .env("HOME", dir)
            .env("SLOPVAC_CACHE_DIR", dir.join("cache"))
            .env("SLOPVAC_NO_UPDATE_CHECK", "1")
            .env("NO_COLOR", "1")
            .args(args)
            .output()
            .expect("run")
    }

    /// A dropped command name with only its own options is legacy 2.x syntax, refused from the
    /// command line alone, even when an option value names an existing file. Any target, also
    /// one after `--`, makes the invocation a lint, as in `compat/matrix.md`.
    #[test]
    fn a_dropped_command_name_is_refused_only_as_legacy_syntax() {
        let dir = project("schema_version = 3\n");
        fs::create_dir(dir.path().join("compile")).expect("dir");
        fs::write(
            dir.path().join("compile/doc.md"),
            "# Title\n\nA clean line.\n",
        )
        .expect("doc");
        let out = run_snapbox(dir.path(), &["compile/", "--format", "json"]);
        assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
        let report = String::from_utf8_lossy(&out.stdout);
        assert!(report.contains("compile/doc.md"), "{report}");

        // Without a `compile` path, a word after `--` is a target: lint reports on it, missing
        // or not.
        let dir = project("schema_version = 3\n");
        fs::write(
            dir.path().join("docs.md"),
            "# Title\n\nWe leverage the tools.\n",
        )
        .expect("doc");
        for target in ["docs.md", "missing.md"] {
            let out = run_snapbox(dir.path(), &["compile", "--format", "sarif", "--", target]);
            let shown = stderr(&out);
            assert!(!shown.contains("removed-option"), "{target}: {shown}");
            let report: serde_json::Value =
                serde_json::from_slice(&out.stdout).expect("a SARIF report on stdout");
            let linted = report["runs"][0]["results"]
                .as_array()
                .expect("results")
                .iter()
                .any(|r| {
                    r["locations"][0]["physicalLocation"]["artifactLocation"]["uri"] == target
                });
            if target == "docs.md" {
                assert!(linted, "docs.md has a finding: {report}");
            } else {
                assert!(!linted, "{report}");
                assert!(
                    shown.contains(target) || report.to_string().contains(target),
                    "{shown}"
                );
            }
        }

        // `--` after an option that takes a value stays the separator: lint reports the missing
        // value, and the word after it is a target, not a removed option.
        let out = run_snapbox(dir.path(), &["compile", "--format", "--", "--no-validate"]);
        assert_eq!(out.status.code(), Some(2));
        assert!(!stderr(&out).contains("removed-option"), "{}", stderr(&out));

        // `slopvac.toml` exists, written by `project`: an option value is never a target.
        for (args, text) in [
            (
                &["compile", "--config", "slopvac.toml"][..],
                "--config is removed in 3.0 with `slopvac compile`: Vale styles are gone. Delete the compile call.",
            ),
            (
                &["compile", "--format", "json"][..],
                "--format is removed in 3.0 with `slopvac compile`: Vale styles are gone. Delete the compile call.",
            ),
            (
                &["compile", "--profile=strict"][..],
                "Delete the compile call. To pick a style preset for lint, set it in slopvac.toml.",
            ),
            (
                &["cache", "--prune"][..],
                "--prune is removed in 3.0 with `slopvac cache`: the Vale cache is gone. Delete the cache call.",
            ),
        ] {
            let out = run_snapbox(dir.path(), args);
            let shown = stderr(&out);
            assert_eq!(out.status.code(), Some(2), "{args:?}: {shown}");
            assert!(shown.contains("error[removed-option]"), "{args:?}: {shown}");
            assert!(shown.contains(text), "{args:?}: {shown}");
        }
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
