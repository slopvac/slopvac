//! Installed-binary tests for the 2.x `setup` command that 3.0 preserves: every built-in
//! harness, `--list`, `--check`, `--remove` and `--root` (the compat rows `cmd:setup`,
//! `opt:setup:*`, `behavior:setup-root` and the built-in half of
//! `behavior:setup-list-remove-check`; `hooks_s5_write.rs` holds the plugin-recipe half).
//!
//! Each test reads the `--format json` report and the files on disk.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use assert_cmd::Command;
use serde_json::Value;

use crate::stderr_mode;

/// Each built-in harness, in `--list` order, with the skill file it installs.
const HARNESSES: [(&str, &str); 7] = [
    ("agents", ".agents/skills/slopvac-prose/SKILL.md"),
    ("codex", ".agents/skills/slopvac-prose/SKILL.md"),
    ("pi", ".agents/skills/slopvac-prose/SKILL.md"),
    ("omp", ".omp/skills/slopvac-prose/SKILL.md"),
    ("kiro", ".kiro/skills/slopvac-prose/SKILL.md"),
    ("claude", ".claude/skills/slopvac-prose/SKILL.md"),
    ("opencode", ".agents/skills/slopvac-prose/SKILL.md"),
];
const CLAUDE_SKILL: &str = ".claude/skills/slopvac-prose/SKILL.md";

#[expect(clippy::expect_used, reason = "test helper: a panic is a failed test")]
fn slopvac(dir: &Path) -> Command {
    let mut cmd = Command::cargo_bin("slopvac").expect("binary builds");
    cmd.env("SLOPVAC_NO_UPDATE_CHECK", "1");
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
    cmd.env("NO_COLOR", "1").current_dir(dir);
    cmd
}

/// The exit code and JSON report of `slopvac setup <args> --format json` in `dir`.
#[expect(
    clippy::expect_used,
    clippy::panic,
    reason = "test helper: a panic is a failed test"
)]
fn setup(dir: &Path, args: &[&str]) -> (Option<i32>, Value) {
    let out = slopvac(dir)
        .arg("setup")
        .args(args)
        .args(["--format", "json"])
        .output()
        .expect("run");
    let report = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{args:?}: no JSON report ({e})"));
    (out.status.code(), report)
}

/// The exit code of `slopvac setup <args> --format json`, for a run that prints no report.
#[expect(clippy::expect_used, reason = "test helper: a panic is a failed test")]
fn setup_code(dir: &Path, args: &[&str]) -> Option<i32> {
    let out = slopvac(dir)
        .arg("setup")
        .args(args)
        .args(["--format", "json"])
        .output()
        .expect("run");
    out.status.code()
}

/// The `(path, state)` of each file in a setup report.
#[expect(clippy::expect_used, reason = "test helper: a panic is a failed test")]
fn states(report: &Value) -> Vec<(String, String)> {
    report["files"]
        .as_array()
        .expect("files")
        .iter()
        .map(|f| {
            let field = |k: &str| f[k].as_str().expect("field").to_owned();
            (field("path"), field("state"))
        })
        .collect()
}

/// Every file under `root`, by relative path, with its bytes.
#[expect(clippy::unwrap_used, reason = "test helper: a panic is a failed test")]
fn tree(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut files = BTreeMap::new();
    let mut dirs = vec![root.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else {
                let rel = path
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                files.insert(rel, fs::read(&path).unwrap());
            }
        }
    }
    files
}

mod compat {
    mod preserve {
        use super::super::*;

        /// Every built-in harness, `opencode` included, installs its skill and then checks it
        /// current.
        /// Compat: cmd:setup, opt:setup:harness
        #[test]
        fn every_built_in_harness_installs_and_then_checks_current() {
            let install_and_check = |harness: &str, skill: &str| {
                let dir = tempfile::tempdir().unwrap();
                let (code, applied) = setup(dir.path(), &[harness]);
                assert_eq!(
                    (code, &applied["mode"]),
                    (Some(0), &Value::from("apply")),
                    "{harness}"
                );
                assert!(
                    tree(dir.path()).contains_key(skill),
                    "{harness}: no {skill}"
                );
                let (code, checked) = setup(dir.path(), &[harness, "--check"]);
                assert_eq!(code, Some(0), "{harness}: {checked}");
                let current = (format!("./{skill}"), "current".to_owned());
                assert!(states(&checked).contains(&current), "{harness}: {checked}");
                for (path, state) in states(&checked) {
                    assert!(
                        state == "current" || state == "disabled",
                        "{harness} {path}: {state}"
                    );
                }
            };
            // One project per harness, set up side by side.
            std::thread::scope(|scope| {
                for (harness, skill) in HARNESSES {
                    scope.spawn(move || install_and_check(harness, skill));
                }
            });
        }

        /// `--list` names every built-in harness with the files it manages and writes nothing.
        /// Compat: opt:setup:--list, behavior:setup-list-remove-check
        #[test]
        fn list_names_every_harness_and_writes_nothing() {
            let dir = tempfile::tempdir().unwrap();
            let (code, listed) = setup(dir.path(), &["--list"]);
            assert_eq!((code, &listed["mode"]), (Some(0), &Value::from("list")));
            let harnesses = listed["harnesses"].as_array().unwrap();
            let names: Vec<&str> = harnesses
                .iter()
                .map(|h| h["name"].as_str().unwrap())
                .collect();
            assert_eq!(names, HARNESSES.map(|(name, _)| name));
            for harness in harnesses {
                assert_eq!(harness["source"], "built-in");
                assert!(
                    !harness["files"].as_array().unwrap().is_empty(),
                    "{harness}"
                );
            }
            assert!(tree(dir.path()).is_empty());
        }

        /// `--check` exits 1 while a managed file is missing or stale and 0 once it is current,
        /// and never writes.
        /// PR-justified: four `setup` runs: `--check` before the install, the install, and
        /// `--check` on a current and on an edited skill. Each state of the files needs its own
        /// run.
        /// Compat: opt:setup:--check, behavior:setup-list-remove-check
        #[test]
        fn check_reports_missing_stale_and_current_without_writing() {
            let dir = tempfile::tempdir().unwrap();
            let (code, fresh) = setup(dir.path(), &["claude", "--check"]);
            assert_eq!((code, &fresh["exit"]), (Some(1), &Value::from(1)));
            assert!(states(&fresh).contains(&(format!("./{CLAUDE_SKILL}"), "missing".into())));
            assert!(tree(dir.path()).is_empty());
            setup(dir.path(), &["claude"]);
            assert_eq!(setup(dir.path(), &["claude", "--check"]).0, Some(0));
            let skill = dir.path().join(CLAUDE_SKILL);
            let mut edited = fs::read(&skill).unwrap();
            edited.extend_from_slice(b"a local edit\n");
            fs::write(&skill, &edited).unwrap();
            let before = tree(dir.path());
            let (code, stale) = setup(dir.path(), &["claude", "--check"]);
            assert_eq!(code, Some(1));
            assert!(states(&stale).contains(&(format!("./{CLAUDE_SKILL}"), "stale".into())));
            assert_eq!(tree(dir.path()), before);
        }

        /// `--remove` deletes the managed skill, edited or not, and the managed block, and keeps
        /// the user's text around the block. A skill file without the ownership marker is kept
        /// byte for byte, and the run exits 2.
        /// PR-justified: four `setup` runs: the install, `--remove`, `--check` and a refused
        /// `--remove`. The row covers a remove of owned files and the refusal of an unowned one.
        /// Compat: opt:setup:--remove, behavior:setup-list-remove-check
        #[test]
        fn remove_deletes_only_what_carries_the_ownership_marker() {
            let dir = tempfile::tempdir().unwrap();
            fs::write(dir.path().join("CLAUDE.md"), "# Notes\n\nKeep this.\n").unwrap();
            setup(dir.path(), &["claude"]);
            let steering = fs::read_to_string(dir.path().join("CLAUDE.md")).unwrap();
            assert!(steering.len() > "# Notes\n\nKeep this.\n".len());
            let skill = dir.path().join(CLAUDE_SKILL);
            let mut edited = fs::read(&skill).unwrap();
            edited.extend_from_slice(b"a local edit\n");
            fs::write(&skill, edited).unwrap();

            let (code, removed) = setup(dir.path(), &["claude", "--remove"]);
            assert_eq!((code, &removed["mode"]), (Some(0), &Value::from("remove")));
            assert!(!skill.exists());
            let kept = fs::read_to_string(dir.path().join("CLAUDE.md")).unwrap();
            assert_eq!(kept.trim_end(), "# Notes\n\nKeep this.");
            assert_eq!(setup(dir.path(), &["claude", "--check"]).0, Some(1));

            fs::create_dir_all(skill.parent().unwrap()).unwrap();
            fs::write(&skill, "my own skill\n").unwrap();
            let before = tree(dir.path());
            assert_eq!(setup_code(dir.path(), &["claude", "--remove"]), Some(2));
            assert_eq!(tree(dir.path()), before);
        }

        /// `--root` installs, checks and removes in another directory and leaves the working
        /// directory alone.
        /// PR-justified: four `setup` runs: the install, `--check` with and without `--root`, and
        /// `--remove`. Each command of the row runs once against the other directory.
        /// Compat: opt:setup:--root, behavior:setup-root
        #[test]
        fn root_targets_another_directory() {
            let dir = tempfile::tempdir().unwrap();
            let cwd = dir.path().join("cwd");
            let target = dir.path().join("target");
            fs::create_dir_all(&cwd).unwrap();
            fs::create_dir_all(&target).unwrap();
            let root = target.to_str().unwrap();
            assert_eq!(setup(&cwd, &["agents", "--root", root]).0, Some(0));
            assert!(tree(&cwd).is_empty());
            let files: Vec<String> = tree(&target).into_keys().collect();
            assert_eq!(
                files,
                [".agents/skills/slopvac-prose/SKILL.md", "AGENTS.md"]
            );
            assert_eq!(
                setup(&cwd, &["agents", "--check", "--root", root]).0,
                Some(0)
            );
            assert_eq!(setup(&cwd, &["agents", "--check"]).0, Some(1));
            assert_eq!(
                setup(&cwd, &["agents", "--remove", "--root", root]).0,
                Some(0)
            );
            assert!(
                !target
                    .join(".agents/skills/slopvac-prose/SKILL.md")
                    .exists()
            );
            assert!(tree(&cwd).is_empty());
        }
    }
}
