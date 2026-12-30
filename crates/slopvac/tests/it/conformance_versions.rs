//! Conformance tests V2, V3, V7 and V8 (policies.md section 4): the refusal of a file newer
//! than this build, unknown keys, the 2.x config refusal and the removed 2.x surfaces, through
//! the installed binary.
//!
//! Each test runs the built binary with an isolated home and cache directory, the update check
//! off, and no colour, logging or CI variable.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::stderr_mode;

use assert_cmd::Command;
use std::fs;
use std::path::Path;

fn slopvac(dir: &Path) -> Command {
    slopvac_at(&assert_cmd::cargo::cargo_bin("slopvac"), dir)
}

/// The binary at `exe`, run in `dir` as [`slopvac`] runs the build.
fn slopvac_at(exe: &Path, dir: &Path) -> Command {
    let mut cmd = Command::new(exe);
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

    /// How a channel lays out an install of the binary under a directory.
    #[derive(Debug, Clone, Copy)]
    enum Channel {
        /// The cargo-dist installer, with its receipt in the config directory.
        Installer,
        /// A keg that Homebrew installed from the slopvac tap.
        Homebrew,
        /// A directory named `Cellar` with no install receipt: no proof of Homebrew.
        CellarWithoutReceipt,
        /// `uv tool install`: the wheel's `RECORD` and uv's tool receipt.
        UvTool,
        /// A pip virtual environment in the project that is not the active one.
        InactiveVenv,
        /// A pip virtual environment outside the project, whose interpreter no message may name.
        VenvOutsideProject,
        /// The build itself, which no channel owns.
        Unowned,
    }

    const RECORD: &str = "../../../bin/slopvac,sha256=x,1\n";

    /// Place the built binary as `channel` installs it under `root`, and return its path. The
    /// binary is hard-linked where it can be, so the copy costs nothing on the same disk.
    fn install(channel: Channel, root: &Path) -> std::path::PathBuf {
        let built = assert_cmd::cargo::cargo_bin("slopvac");
        let wheel = |env: &Path, installer: &str| {
            let info = env.join("lib/python3.13/site-packages/slopvac-3.0.0.dist-info");
            fs::create_dir_all(&info).unwrap();
            fs::write(info.join("RECORD"), RECORD).unwrap();
            fs::write(info.join("INSTALLER"), installer).unwrap();
            env.join("bin")
        };
        let bin = match channel {
            Channel::Installer => {
                let prefix = root.join("installer");
                let receipt = serde_json::json!({
                    "binaries": ["slopvac"],
                    "install_layout": "cargo-home",
                    "install_prefix": prefix,
                    "source": {"app_name": "slopvac"},
                });
                fs::create_dir_all(root.join("config/slopvac")).unwrap();
                fs::write(
                    root.join("config/slopvac/slopvac-receipt.json"),
                    receipt.to_string(),
                )
                .unwrap();
                prefix.join("bin")
            }
            Channel::Homebrew | Channel::CellarWithoutReceipt => {
                let keg = root.join("Cellar/slopvac/3.0.0");
                fs::create_dir_all(&keg).unwrap();
                // The `brew` of the prefix whose `Cellar` holds the keg, first on `PATH`.
                fs::create_dir_all(root.join("bin")).unwrap();
                fs::write(root.join("bin/brew"), "").unwrap();
                if matches!(channel, Channel::Homebrew) {
                    fs::write(
                        keg.join("INSTALL_RECEIPT.json"),
                        r#"{"source":{"tap":"slopvac/tap"}}"#,
                    )
                    .unwrap();
                }
                keg.join("bin")
            }
            Channel::UvTool => {
                let env = root.join("uv/tools/slopvac");
                let bin = wheel(&env, "uv\n");
                fs::write(
                    env.join("uv-receipt.toml"),
                    "[tool]\nrequirements = [{ name = \"slopvac\" }]\n",
                )
                .unwrap();
                bin
            }
            Channel::InactiveVenv | Channel::VenvOutsideProject => {
                let env = if matches!(channel, Channel::InactiveVenv) {
                    root.join("project/venv")
                } else {
                    root.join("venv")
                };
                let bin = wheel(&env, "pip\n");
                fs::create_dir_all(&bin).unwrap();
                fs::write(bin.join("python3.13"), "").unwrap();
                bin
            }
            Channel::Unowned => return built,
        };
        fs::create_dir_all(&bin).unwrap();
        let exe = bin.join("slopvac");
        if fs::hard_link(&built, &exe).is_err() {
            fs::copy(&built, &exe).unwrap();
        }
        exe
    }

    /// The advice that `channel` gives for an install, to a run in the project.
    fn advice(channel: Channel) -> String {
        let command = |command: &str| format!("upgrade slopvac with `{command}`");
        match channel {
            Channel::Installer => command("slopvac self update"),
            Channel::Homebrew => command("brew upgrade slopvac/tap/slopvac"),
            Channel::UvTool => command("uv tool upgrade slopvac"),
            Channel::InactiveVenv => command("./venv/bin/python3.13 -m pip install --upgrade slopvac"),
            Channel::CellarWithoutReceipt | Channel::VenvOutsideProject | Channel::Unowned => {
                "download the latest slopvac release from https://github.com/slopvac/slopvac/releases"
                    .to_owned()
            }
        }
    }

    /// A refusal of a file newer than this build: the project config, which is that file or
    /// names it as `b.toml`, and the command that reads it.
    #[derive(Debug, Clone, Copy)]
    struct Refusal {
        config: &'static str,
        /// The text of `b.toml`.
        named: &'static str,
        args: &'static [&'static str],
        code: &'static str,
        /// The exit code: 2 for a run that stops incomplete, 1 for a `validate` finding.
        exit: i32,
    }

    const NEWER_CONFIG: &str = "schema_version = 4\n";
    /// A newer file whose `entries` a 3.x blocklist reader cannot decode.
    const NEWER_SHAPE: &str = "schema_version = 4\nentries = {}\n";
    const NAMES_BLOCKLIST: &str = "schema_version = 3\n[terms]\nblocklists = [\"b.toml\"]\n";
    const NAMES_TERMS: &str = "schema_version = 3\n[terms]\nfiles = [\"b.toml\"]\n";

    const REFUSALS: [Refusal; 7] = [
        Refusal {
            config: NEWER_CONFIG,
            named: NEWER_CONFIG,
            args: &["lint", "doc.md"],
            code: "config-unsupported-version",
            exit: 2,
        },
        Refusal {
            config: NEWER_CONFIG,
            named: NEWER_CONFIG,
            args: &["validate", "slopvac.toml"],
            code: "config-unsupported-version",
            exit: 2,
        },
        Refusal {
            config: NAMES_BLOCKLIST,
            named: NEWER_CONFIG,
            args: &["lint", "doc.md"],
            code: "terms-invalid",
            exit: 2,
        },
        Refusal {
            config: NAMES_BLOCKLIST,
            named: NEWER_CONFIG,
            args: &["validate"],
            code: "terms-invalid",
            exit: 1,
        },
        Refusal {
            config: NAMES_BLOCKLIST,
            named: NEWER_SHAPE,
            args: &["lint", "doc.md"],
            code: "terms-invalid",
            exit: 2,
        },
        Refusal {
            config: NAMES_BLOCKLIST,
            named: NEWER_SHAPE,
            args: &["validate"],
            code: "terms-invalid",
            exit: 1,
        },
        Refusal {
            config: NAMES_TERMS,
            named: NEWER_CONFIG,
            args: &["lint", "doc.md"],
            code: "terms-invalid",
            exit: 2,
        },
    ];

    /// Conformance: V2
    ///
    /// A config, blocklist or terms file above the supported range fails with its code, the
    /// version found, the version this build reads, and the upgrade advice of the channel that owns the running binary: its
    /// command only when that channel's own record of the install is there, and the releases
    /// page otherwise. A binary in a virtual environment that is not the active one names its
    /// own interpreter, by its path from the project; an interpreter outside the project cannot
    /// be named, because no message shows an absolute path outside it.
    #[rstest]
    #[case::installer(Channel::Installer)]
    #[case::homebrew(Channel::Homebrew)]
    #[case::cellar_without_receipt(Channel::CellarWithoutReceipt)]
    #[case::uv_tool(Channel::UvTool)]
    #[case::inactive_venv(Channel::InactiveVenv)]
    #[case::venv_outside_project(Channel::VenvOutsideProject)]
    #[case::unowned(Channel::Unowned)]
    fn heavy_an_artifact_above_the_supported_range_is_refused_with_the_upgrade_advice(
        #[case] channel: Channel,
    ) {
        let installs = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        let root = fs::canonicalize(installs.path()).unwrap();
        let dir = root.join("project");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("doc.md"), "# Title\n\nWe leverage the tools.\n").unwrap();
        let exe = install(channel, &root);
        let expected = advice(channel);
        // The installer's binary is the `slopvac` on `PATH`, so `slopvac self update` runs it,
        // and the keg's prefix holds the first `brew`.
        let mut path = vec![root.join("installer/bin"), root.join("bin")];
        path.extend(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        ));
        let path = std::env::join_paths(path).unwrap();
        for refusal in REFUSALS {
            fs::write(dir.join("slopvac.toml"), refusal.config).unwrap();
            fs::write(dir.join("b.toml"), refusal.named).unwrap();
            let out = slopvac_at(&exe, &dir)
                .env("XDG_CONFIG_HOME", root.join("config"))
                .env("VIRTUAL_ENV", root.join("active-venv"))
                .env("UV_TOOL_DIR", root.join("uv/tools"))
                .env("PATH", &path)
                .args(refusal.args)
                .output()
                .expect("run");
            let shown = stderr(&out) + &String::from_utf8_lossy(&out.stdout);
            assert_eq!(
                out.status.code(),
                Some(refusal.exit),
                "{refusal:?}: {shown}"
            );
            // One refusal, which carries the code, both versions and the advice.
            let errors: Vec<&str> = shown
                .split("error[")
                .skip(1)
                .map(|e| e.split("\nnotice[").next().unwrap_or(e))
                .collect();
            assert_eq!(errors.len(), 1, "{refusal:?}: {shown}");
            let error = errors[0];
            assert!(
                error.starts_with(&format!("{}]", refusal.code)),
                "{refusal:?}: {shown}"
            );
            // A terms file's refusal names the field, never the value it holds.
            let wanted = if refusal.code == "terms-invalid" {
                "`schema_version` that is newer"
            } else {
                "schema_version = 4"
            };
            assert!(error.contains(wanted), "{refusal:?}: {shown}");
            assert!(
                refusal.code != "terms-invalid" || !error.contains("= 4"),
                "{refusal:?}: {shown}"
            );
            assert!(
                error.contains("this build reads version 3"),
                "{refusal:?}: {shown}"
            );
            assert!(
                error.contains(&expected),
                "{refusal:?}: {expected}\n{shown}"
            );
            assert!(
                !shown.contains("set `schema_version = 3`"),
                "{refusal:?}: {shown}"
            );
        }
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

    /// Conformance: V7
    ///
    /// The nested case.
    ///
    /// Exception to the snapbox row of `docs/testing-rust.md`: this file's
    /// `slopvac()` helper is `assert_cmd` for every case, and the test reads stderr and the JSON
    /// report apart, so it keeps the helper rather than mix two command builders in one file.
    #[test]
    fn a_nested_2x_config_leaves_out_only_the_inputs_under_it() {
        let dir = project("schema_version = 3\n");
        fs::create_dir(dir.path().join("sub")).expect("sub");
        fs::write(dir.path().join("sub/slopvac.toml"), "schema_version = 2\n").expect("config");
        fs::write(dir.path().join("sub/doc.md"), "# Title\n\nThe cat sat.\n").expect("doc");
        let out = slopvac(dir.path())
            .args(["lint", "--format", "json", "."])
            .output()
            .expect("run");
        let shown = stderr(&out);
        assert_eq!(out.status.code(), Some(2), "{shown}");
        assert!(shown.contains("error[config-legacy-version]"), "{shown}");
        assert!(shown.contains("sub/slopvac.toml"), "{shown}");
        let report: serde_json::Value =
            serde_json::from_slice(&out.stdout).expect("a JSON report on stdout");
        let paths: Vec<&str> = report["documents"]
            .as_array()
            .expect("documents")
            .iter()
            .map(|d| d["path"].as_str().expect("path"))
            .collect();
        assert_eq!(paths, ["doc.md"]);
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
    fn nightly_each_removed_2x_option_fails_with_an_error_and_exit_2() {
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
    fn heavy_a_dropped_command_name_is_refused_only_as_legacy_syntax() {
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
