//! Installed-binary tests for `slopvac init` (compat rows `cmd:init`,
//! `opt:init:--force`, `--path`, `--skip-agents`, `--harness`, `--no-skills`,
//! `--profile` (removed), `behavior:init-flags`, `behavior:init-idempotence`).
//!
//! The written file is checked with `slopvac validate`.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use assert_cmd::Command;
use predicates::prelude::*;
use slopvac_fs::fork_fence::FencedCommand as _;
use std::fs;
use std::path::Path;

fn slopvac(dir: &Path) -> Command {
    let mut cmd = Command::cargo_bin("slopvac").expect("binary builds");
    // Tests stay off the network: the update notice may refresh its cache after lint, doctor and prime.
    cmd.env("SLOPVAC_NO_UPDATE_CHECK", "1");
    for var in [
        "SLOPVAC_OFFLINE",
        "SLOPVAC_LOG",
        "FORCE_COLOR",
        "CLICOLOR_FORCE",
    ] {
        cmd.env_remove(var);
    }
    cmd.env("NO_COLOR", "1").current_dir(dir);
    cmd
}

#[test]
fn validate_flags_a_broken_value_in_the_written_config() {
    let dir = tempfile::tempdir().unwrap();
    slopvac(dir.path())
        .args(["init", "--skip-agents"])
        .assert()
        .code(0);
    let path = dir.path().join("slopvac.toml");
    let text = fs::read_to_string(&path).unwrap();
    fs::write(
        &path,
        text.replace("# profile = \"normal\"", "profile = \"nope\""),
    )
    .unwrap();
    slopvac(dir.path())
        .args(["validate", "--config", "slopvac.toml"])
        .assert()
        .code(2)
        .stdout(predicate::str::starts_with("error[config-invalid-value]: "));
}

#[test]
fn the_written_config_is_commented_so_a_reader_sees_every_setting() {
    let dir = tempfile::tempdir().unwrap();
    slopvac(dir.path())
        .args(["init", "--skip-agents"])
        .assert()
        .code(0);
    let text = fs::read_to_string(dir.path().join("slopvac.toml")).unwrap();
    for section in [
        "# [thresholds]",
        "# [guidance]",
        "# [[plugins]]",
        "# [[overrides]]",
    ] {
        assert!(text.contains(section), "missing {section}");
    }
    assert!(text.lines().all(|l| l.len() <= 80), "a line is too long");
}

#[test]
fn a_second_init_keeps_the_existing_file() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("slopvac.toml");
    fs::write(&file, "schema_version = 3\n# mine\n").unwrap();
    slopvac(dir.path())
        .args(["init", "--skip-agents"])
        .assert()
        .code(0)
        .stdout("slopvac.toml exists; keeping it.\nnext: slopvac prime\n");
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "schema_version = 3\n# mine\n"
    );
}

#[test]
fn the_default_harness_writes_the_agents_md_steering_block() {
    let dir = tempfile::tempdir().unwrap();
    slopvac(dir.path())
        .arg("init")
        .assert()
        .code(0)
        .stdout(predicate::str::contains("harnesses: agents\n"));
    let steering = fs::read_to_string(dir.path().join("AGENTS.md")).expect("AGENTS.md");
    assert!(steering.contains("slopvac"), "{steering}");
}

#[test]
fn a_named_harness_writes_its_own_steering_file_and_skill() {
    let dir = tempfile::tempdir().unwrap();
    slopvac(dir.path())
        .args(["init", "--harness", "claude"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("harnesses: claude\n"));
    assert!(dir.path().join("CLAUDE.md").is_file());
    assert!(dir.path().join(".claude/skills").is_dir());
}

#[test]
fn harness_may_repeat_and_a_repeat_is_set_up_once() {
    let dir = tempfile::tempdir().unwrap();
    slopvac(dir.path())
        .args([
            "init",
            "--harness",
            "claude",
            "--harness",
            "codex",
            "--harness",
            "claude",
        ])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("harnesses: claude, codex\n"));
    assert!(dir.path().join("CLAUDE.md").is_file());
    assert!(dir.path().join("AGENTS.md").is_file());
}

#[test]
fn skip_agents_conflicts_with_harness_options() {
    let dir = tempfile::tempdir().unwrap();
    for extra in [&["--harness", "claude"][..], &["--no-skills"][..]] {
        slopvac(dir.path())
            .args(["init", "--skip-agents"])
            .args(extra)
            .assert()
            .code(2)
            .stderr(
                "error[usage]: --skip-agents writes no steering; drop --harness and --no-skills.\n",
            );
    }
    assert!(
        !dir.path().join("slopvac.toml").exists(),
        "nothing is written on a usage error"
    );
}

#[test]
fn an_unknown_harness_is_a_usage_error() {
    let dir = tempfile::tempdir().unwrap();
    slopvac(dir.path())
        .args(["init", "--harness", "emacs"])
        .assert()
        .code(2)
        .stderr(predicate::str::starts_with("error[usage]: "));
}

#[test]
fn a_directory_as_path_is_a_usage_error() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("conf")).unwrap();
    slopvac(dir.path())
        .args(["init", "--skip-agents", "--path", "conf"])
        .assert()
        .code(2)
        .stderr("error[usage]: --path conf is a directory.\n");
}

#[test]
fn an_absolute_path_outside_the_working_directory_is_redacted() {
    let work = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir().unwrap();
    let file = target.path().join("slopvac.toml");
    let out = slopvac(work.path())
        .args(["init", "--skip-agents", "--path"])
        .arg(&file)
        .output()
        .expect("run");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0));
    assert!(
        stdout.starts_with("wrote <external>/slopvac.toml\n"),
        "{stdout}"
    );
    assert!(
        !stdout.contains(&target.path().display().to_string()),
        "{stdout}"
    );
    assert!(file.is_file());
}

#[test]
fn a_write_failure_is_an_incomplete_run_that_hides_the_path() {
    let work = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir().unwrap();
    let blocker = target.path().join("blocker");
    fs::write(&blocker, "").unwrap();
    let out = slopvac(work.path())
        .args(["init", "--skip-agents", "--path"])
        .arg(blocker.join("slopvac.toml"))
        .output()
        .expect("run");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(
        stderr,
        "error[output-failed]: <external>/slopvac.toml: cannot write: not a directory\n"
    );
    assert!(
        !stderr.contains(&target.path().display().to_string()),
        "{stderr}"
    );
}

#[cfg(unix)]
#[test]
fn a_failed_write_leaves_the_existing_config_untouched() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("slopvac.toml");
    fs::write(&file, "schema_version = 3\n# mine\n").unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o555)).unwrap();
    // A read-only directory refuses the temporary sibling; skip when the user can write anyway.
    let probe = dir.path().join("probe");
    let writable = fs::write(&probe, "").is_ok();
    let result = slopvac(dir.path())
        .args(["init", "--skip-agents", "--force"])
        .output()
        .expect("run");
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
    if writable {
        return;
    }
    assert_eq!(result.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&result.stderr).starts_with("error[output-failed]: "));
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "schema_version = 3\n# mine\n"
    );
}

#[test]
fn init_leaves_no_temporary_files_next_to_the_config() {
    let dir = tempfile::tempdir().unwrap();
    slopvac(dir.path())
        .args(["init", "--skip-agents"])
        .assert()
        .code(0);
    let names: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(names, ["slopvac.toml"]);
}

#[test]
fn init_without_a_reviewer_keeps_an_installed_reviewer_and_skill() {
    use slopvac_agents::{content::BlockKind, harness, setup};
    let dir = tempfile::tempdir().unwrap();
    setup::execute(&setup::Options {
        harness: Some("claude".into()),
        list: false,
        remove: false,
        check: false,
        root: dir.path().into(),
        block: BlockKind::Standard,
        no_skill: false,
        agent: true,
        reviewer_model: None,
    })
    .unwrap();
    let h = harness::find("claude").unwrap();
    let skill = dir.path().join(h.skill_path().unwrap().unwrap());
    let reviewer = dir.path().join(h.agent_path().unwrap().unwrap());
    assert!(skill.is_file() && reviewer.is_file());
    slopvac(dir.path())
        .args(["init", "--harness", "claude", "--no-skills"])
        .assert()
        .code(0);
    assert!(reviewer.is_file(), "init removed the reviewer file");
    assert!(skill.is_file(), "init --no-skills removed the skill");
}

#[test]
fn nested_path_puts_steering_and_skills_beside_the_config() {
    let work = tempfile::tempdir().unwrap();
    slopvac(work.path())
        .args([
            "init",
            "--path",
            "conf/sub/slopvac.toml",
            "--harness",
            "claude",
        ])
        .assert()
        .code(0);
    let nested = work.path().join("conf/sub");
    assert!(nested.join("CLAUDE.md").is_file());
    assert!(nested.join(".claude/skills").is_dir());
    assert!(
        !work.path().join("CLAUDE.md").exists(),
        "steering landed in the cwd"
    );
    assert!(
        !work.path().join(".claude").exists(),
        "skills landed in the cwd"
    );
}

#[test]
fn external_path_with_agents_enabled_prints_no_absolute_path() {
    let work = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir().unwrap();
    let out = slopvac(work.path())
        .args(["init", "--harness", "claude", "--path"])
        .arg(target.path().join("slopvac.toml"))
        .output()
        .expect("run");
    assert_eq!(out.status.code(), Some(0));
    let all = [out.stdout, out.stderr].concat();
    let all = String::from_utf8_lossy(&all);
    assert!(all.contains("<external>/CLAUDE.md"), "{all}");
    assert!(!all.contains(&target.path().display().to_string()), "{all}");
    assert!(target.path().join("CLAUDE.md").is_file());
}

#[test]
fn a_setup_error_under_an_external_path_prints_no_absolute_path() {
    let work = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir().unwrap();
    // A lone begin marker makes the steering file malformed, so setup fails.
    fs::write(target.path().join("AGENTS.md"), "<!-- slopvac:begin -->\n").unwrap();
    let out = slopvac(work.path())
        .args(["init", "--path"])
        .arg(target.path().join("slopvac.toml"))
        .output()
        .expect("run");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr.starts_with("error["), "{stderr}");
    assert!(
        !stderr.contains(&target.path().display().to_string()),
        "{stderr}"
    );
    assert!(stderr.contains("in <external>/AGENTS.md;"), "{stderr}");
}

#[test]
fn a_setup_error_under_the_run_root_names_the_path_relative_to_it() {
    // On macOS the temp dir is `/var/...`, an alias of the `/private/var/...` the process
    // reports as its working directory, so this also covers a non-canonical argument there.
    let work = tempfile::tempdir().unwrap();
    fs::write(work.path().join("AGENTS.md"), "<!-- slopvac:begin -->\n").unwrap();
    let out = slopvac(work.path())
        .args(["init", "--path"])
        .arg(work.path().join("slopvac.toml"))
        .output()
        .expect("run");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr.contains("in AGENTS.md;"), "{stderr}");
    assert!(
        !stderr.contains(&work.path().display().to_string()),
        "{stderr}"
    );
}

#[cfg(unix)]
#[test]
fn a_setup_error_under_a_symlinked_run_root_is_not_reported_as_external() {
    let base = tempfile::tempdir().unwrap();
    let real = base.path().canonicalize().unwrap().join("real");
    fs::create_dir(&real).unwrap();
    fs::write(real.join("AGENTS.md"), "<!-- slopvac:begin -->\n").unwrap();
    let alias = base.path().join("alias");
    std::os::unix::fs::symlink(&real, &alias).unwrap();
    // The process runs in `real`; the project is named through the alias.
    let out = slopvac(&real)
        .args(["init", "--path"])
        .arg(alias.join("slopvac.toml"))
        .output()
        .expect("run");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr.contains("in AGENTS.md;"), "{stderr}");
}

/// Run `slopvac init --skip-agents [extra]` in `dir` under the given umask.
#[cfg(unix)]
fn init_with_umask(dir: &Path, umask: &str, extra: &[&str]) {
    let status = std::process::Command::new("sh")
        .arg("-c")
        .arg(format!("umask {umask}; exec \"$0\" \"$@\""))
        .arg(env!("CARGO_BIN_EXE_slopvac"))
        .args(["init", "--skip-agents"])
        .args(extra)
        .current_dir(dir)
        .env("NO_COLOR", "1")
        .status_fenced()
        .expect("run");
    assert!(status.success());
}

#[cfg(unix)]
fn mode_of(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[cfg(unix)]
#[test]
fn a_new_config_gets_the_mode_the_umask_allows() {
    for (umask, want) in [("022", 0o644), ("077", 0o600), ("002", 0o664)] {
        let dir = tempfile::tempdir().unwrap();
        init_with_umask(dir.path(), umask, &[]);
        assert_eq!(
            mode_of(&dir.path().join("slopvac.toml")),
            want,
            "umask {umask}"
        );
    }
}

#[cfg(unix)]
#[test]
fn force_keeps_the_mode_of_the_file_it_replaces() {
    use std::os::unix::fs::PermissionsExt;
    for mode in [0o600, 0o660, 0o640] {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("slopvac.toml");
        fs::write(&file, "old\n").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(mode)).unwrap();
        init_with_umask(dir.path(), "022", &["--force"]);
        assert!(fs::read_to_string(&file).unwrap().starts_with("# slopvac"));
        assert_eq!(mode_of(&file), mode, "was {mode:o}");
    }
}

#[test]
fn init_suggests_the_google_preset_for_a_vale_google_repo() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join(".vale.ini"),
        "[*.md]\nBasedOnStyles = Google\n",
    )
    .unwrap();
    slopvac(dir.path())
        .args(["init", "--skip-agents"])
        .assert()
        .code(0)
        .stdout(
            "wrote slopvac.toml\n\
             house style: Google developer documentation style guide: suggest the \"google\" preset (.vale.ini:2)\n\
             next: slopvac prime\n",
        );
}

#[test]
fn init_reports_an_oversized_style_file_as_an_info_notice_and_still_succeeds() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("STYLE.md"), "x".repeat(1024 * 1024 + 1)).unwrap();
    slopvac(dir.path())
        .args(["init", "--skip-agents"])
        .assert()
        .code(0)
        .stdout(
            "wrote slopvac.toml\n\
             notice[style-detect-file-too-large]: STYLE.md is over the 1 MiB style detection limit; house-style detection skipped it.\n\
             next: slopvac prime\n",
        );
    assert!(dir.path().join("slopvac.toml").is_file());
}

mod compat {
    mod preserve {
        use super::super::*;

        /// Every file under `root`, by relative path, with its bytes.
        fn tree(root: &Path) -> std::collections::BTreeMap<String, Vec<u8>> {
            let mut files = std::collections::BTreeMap::new();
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

        /// A second init keeps every file byte for byte, an edited config included; only
        /// `--force` rewrites the config.
        /// Compat: behavior:init-idempotence
        #[test]
        fn a_second_init_changes_no_file_unless_forced() {
            let dir = tempfile::tempdir().unwrap();
            slopvac(dir.path()).arg("init").assert().code(0);
            let config = dir.path().join("slopvac.toml");
            let mut edited = fs::read(&config).unwrap();
            edited.extend_from_slice(b"# a local note\n");
            fs::write(&config, &edited).unwrap();
            let before = tree(dir.path());
            assert!(before.contains_key("AGENTS.md"), "{:?}", before.keys());
            slopvac(dir.path()).arg("init").assert().code(0);
            assert_eq!(tree(dir.path()), before);
            slopvac(dir.path())
                .args(["init", "--force"])
                .assert()
                .code(0);
            let after = tree(dir.path());
            assert_ne!(after["slopvac.toml"], edited);
            assert_eq!(
                after.keys().collect::<Vec<_>>(),
                before.keys().collect::<Vec<_>>()
            );
            for (path, bytes) in &after {
                if path != "slopvac.toml" {
                    assert_eq!(bytes, &before[path], "{path}");
                }
            }
        }

        /// Each `--harness` gets its steering file and skill, `opencode` included, and no other
        /// harness's files are written.
        /// Compat: opt:init:--harness, behavior:init-flags
        #[test]
        fn harness_sets_up_each_named_harness() {
            let dir = tempfile::tempdir().unwrap();
            slopvac(dir.path())
                .args(["init", "--harness", "claude", "--harness", "kiro"])
                .assert()
                .code(0);
            let files: Vec<String> = tree(dir.path()).into_keys().collect();
            assert_eq!(
                files,
                [
                    ".claude/skills/slopvac-prose/SKILL.md",
                    ".kiro/skills/slopvac-prose/SKILL.md",
                    ".kiro/steering/slopvac.md",
                    "CLAUDE.md",
                    "slopvac.toml",
                ]
            );
            let dir = tempfile::tempdir().unwrap();
            slopvac(dir.path())
                .args(["init", "--harness", "opencode"])
                .assert()
                .code(0);
            let check = slopvac(dir.path())
                .args(["setup", "opencode", "--check", "--format", "json"])
                .output()
                .unwrap();
            assert_eq!(check.status.code(), Some(0));
            let report: serde_json::Value = serde_json::from_slice(&check.stdout).unwrap();
            assert_eq!(report["exit"], 0, "{report}");
        }

        /// Compat: cmd:init
        #[test]
        fn init_writes_a_config_that_slopvac_validate_accepts() {
            let dir = tempfile::tempdir().unwrap();
            slopvac(dir.path())
                .args(["init", "--skip-agents"])
                .assert()
                .code(0)
                .stdout("wrote slopvac.toml\nnext: slopvac prime\n");
            slopvac(dir.path())
                .args(["validate", "--config", "slopvac.toml"])
                .assert()
                .code(0)
                .stdout("checked 1 file(s): 0 problem(s)\n");
            let text = fs::read_to_string(dir.path().join("slopvac.toml")).unwrap();
            assert!(text.contains("\nschema_version = 3\n"));
            assert!(text.contains("\n# profile = \"normal\"\n"));
            assert!(!text.contains("\nprofile = "));
        }

        /// Compat: opt:init:--force
        #[test]
        fn force_overwrites_the_existing_file() {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("slopvac.toml");
            fs::write(&file, "old\n").unwrap();
            slopvac(dir.path())
                .args(["init", "--skip-agents", "--force"])
                .assert()
                .code(0)
                .stdout(predicate::str::starts_with("wrote slopvac.toml\n"));
            assert!(
                fs::read_to_string(&file)
                    .unwrap()
                    .starts_with("# slopvac configuration.")
            );
        }

        /// Compat: opt:init:--path, behavior:init-flags
        #[test]
        fn path_chooses_the_file_and_creates_its_directories() {
            let dir = tempfile::tempdir().unwrap();
            slopvac(dir.path())
                .args(["init", "--skip-agents", "--path", "conf/sub/slopvac.toml"])
                .assert()
                .code(0)
                .stdout(predicate::str::starts_with("wrote conf/sub/slopvac.toml\n"));
            assert!(dir.path().join("conf/sub/slopvac.toml").is_file());
        }

        /// Compat: opt:init:--no-skills, behavior:init-flags
        #[test]
        fn no_skills_writes_the_steering_but_no_skill() {
            let dir = tempfile::tempdir().unwrap();
            slopvac(dir.path())
                .args(["init", "--harness", "claude", "--no-skills"])
                .assert()
                .code(0);
            assert!(dir.path().join("CLAUDE.md").is_file());
            assert!(!dir.path().join(".claude/skills").exists());
        }

        /// Compat: opt:init:--skip-agents
        #[test]
        fn skip_agents_writes_no_steering() {
            let dir = tempfile::tempdir().unwrap();
            slopvac(dir.path())
                .args(["init", "--skip-agents"])
                .assert()
                .code(0);
            assert!(!dir.path().join("AGENTS.md").exists());
        }
    }
}

#[test]
fn a_path_through_a_missing_directory_installs_the_harness_at_the_resolved_root() {
    let dir = tempfile::tempdir().unwrap();
    slopvac(dir.path())
        .args(["init", "--path", "missing/../slopvac.toml"])
        .assert()
        .code(0);
    assert!(dir.path().join("slopvac.toml").is_file());
    assert!(dir.path().join("AGENTS.md").is_file());
    assert!(!dir.path().join("missing").exists());
}

/// A file that `init` wrote must lint without a configuration error: the managed marker in
/// the skill is no inline directive.
#[test]
fn lint_finds_nothing_in_the_files_init_wrote() {
    let dir = tempfile::tempdir().unwrap();
    let git = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(dir.path())
        .status_fenced()
        .unwrap();
    assert!(git.success());
    slopvac(dir.path()).arg("init").assert().code(0);
    let out = slopvac(dir.path())
        .args(["lint", ".", "--format", "json"])
        .assert()
        .code(predicate::in_iter([0, 1]))
        .get_output()
        .stdout
        .clone();
    let report: serde_json::Value = serde_json::from_slice(&out).unwrap();
    // The skill is among the documents linted, so zero errors is not an empty scan.
    let linted: Vec<&str> = report["documents"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d["path"].as_str())
        .collect();
    assert!(
        linted.contains(&".agents/skills/slopvac-prose/SKILL.md"),
        "{linted:?}"
    );
    assert_eq!(report["summary"]["findings"], 0, "{report}");
    assert_eq!(report["summary"]["errors"], 0, "{report}");
}

/// `init` leaves `profile` unset, so the genre of each file picks its strictness: strict for
/// reference docs and agent files.
#[test]
fn fresh_init_lets_genres_pick_the_profile() {
    let dir = tempfile::tempdir().unwrap();
    slopvac(dir.path()).arg("init").assert().code(0);
    fs::create_dir_all(dir.path().join("docs/reference")).unwrap();
    fs::write(
        dir.path().join("docs/reference/api.md"),
        "# API\n\nRun it.\n",
    )
    .unwrap();
    let out = slopvac(dir.path())
        .args(["lint", ".", "--format", "json"])
        .assert()
        .code(predicate::in_iter([0, 1]))
        .get_output()
        .stdout
        .clone();
    let report: serde_json::Value = serde_json::from_slice(&out).unwrap();
    let profile_of = |path: &str| {
        report["documents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["path"] == path)
            .unwrap_or_else(|| panic!("{path} not linted: {report}"))["profile"]
            .clone()
    };
    assert_eq!(profile_of("docs/reference/api.md"), "strict");
    assert_eq!(profile_of("AGENTS.md"), "strict");
}

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// Every entry under `root` with its type and contents: a file's bytes, a link's target, and
/// a directory as its own row, so a leftover temporary file or empty directory shows.
fn tree(root: &Path) -> std::io::Result<Vec<(String, &'static str, Vec<u8>)>> {
    fn walk(
        dir: &Path,
        root: &Path,
        out: &mut Vec<(String, &'static str, Vec<u8>)>,
    ) -> std::io::Result<()> {
        let mut entries = fs::read_dir(dir)?.collect::<Result<Vec<_>, _>>()?;
        entries.sort_by_key(fs::DirEntry::file_name);
        for e in entries {
            let path = e.path();
            let rel = path
                .strip_prefix(root)
                .map_err(std::io::Error::other)?
                .display()
                .to_string();
            let meta = fs::symlink_metadata(&path)?;
            if meta.is_dir() {
                out.push((rel, "dir", Vec::new()));
                walk(&path, root, out)?;
            } else if meta.is_symlink() {
                let to = fs::read_link(&path)?.display().to_string();
                out.push((rel, "link", to.into_bytes()));
            } else {
                out.push((rel, "file", fs::read(&path)?));
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(root, root, &mut out)?;
    Ok(out)
}

/// The code of a refusal by the harness preflight.
const UNSAFE: &str = "steering-unsafe-target";

/// Run `init` with `args` in `work` and require a refusal with `code` (exit 2, empty stdout)
/// that leaves every entry under `watched` as it was: bytes, entry types, link targets and
/// directories.
fn refused_unchanged(work: &Path, watched: &Path, args: &[&str], code: &str) -> TestResult {
    let before = tree(watched)?;
    slopvac(work)
        .arg("init")
        .args(args)
        .assert()
        .code(2)
        .stdout("")
        .stderr(predicate::str::starts_with(format!("error[{code}]: ")));
    assert_eq!(tree(watched)?, before, "{args:?}");
    Ok(())
}

/// The single-harness refusal: the skill path is a directory, so the install refuses. `init`
/// checks every harness before it publishes the config, so the config is not written either
/// (8l4.11.63).
#[test]
fn a_harness_refusal_leaves_the_tree_unchanged() -> TestResult {
    let work = tempfile::tempdir()?;
    fs::create_dir_all(work.path().join(".agents/skills/slopvac-prose/SKILL.md"))?;
    refused_unchanged(work.path(), work.path(), &["--harness", "agents"], UNSAFE)
}

/// With `--force`, a refusal also leaves the existing config as it was.
#[test]
fn a_harness_refusal_under_force_keeps_the_existing_config() -> TestResult {
    let work = tempfile::tempdir()?;
    fs::write(work.path().join("slopvac.toml"), "# mine\n")?;
    fs::create_dir_all(work.path().join(".agents/skills/slopvac-prose/SKILL.md"))?;
    refused_unchanged(
        work.path(),
        work.path(),
        &["--force", "--harness", "agents"],
        UNSAFE,
    )
}

/// In a project directory that does not exist yet, a config path that is also the steering file
/// refuses, and the directory is not created.
#[test]
fn a_config_that_is_the_steering_file_of_a_new_project_leaves_the_tree_unchanged() -> TestResult {
    let work = tempfile::tempdir()?;
    let args = ["--path", "new/AGENTS.md", "--harness", "agents"];
    refused_unchanged(work.path(), work.path(), &args, UNSAFE)
}

/// A later harness's refusal leaves the earlier harness's files unwritten: `claude` installs
/// cleanly, `omp` refuses because its skill path is a directory.
#[test]
fn a_later_harness_refusal_leaves_the_earlier_harness_unwritten() -> TestResult {
    let work = tempfile::tempdir()?;
    fs::create_dir_all(work.path().join(".omp/skills/slopvac-prose/SKILL.md"))?;
    let args = ["--harness", "claude", "--harness", "omp"];
    refused_unchanged(work.path(), work.path(), &args, UNSAFE)
}

/// Review round 2: `.omp` links to the config that `init` is about to create.
#[cfg(unix)]
#[test]
fn a_harness_directory_linked_to_the_new_config_leaves_the_tree_unchanged() -> TestResult {
    let work = tempfile::tempdir()?;
    std::os::unix::fs::symlink("target.md", work.path().join(".omp"))?;
    let args = [
        "--path",
        "target.md",
        "--harness",
        "agents",
        "--harness",
        "omp",
    ];
    refused_unchanged(work.path(), work.path(), &args, UNSAFE)
}

/// Review round 2: the steering file links to the config that `init` is about to create.
#[cfg(unix)]
#[test]
fn a_steering_file_linked_to_the_new_config_leaves_the_tree_unchanged() -> TestResult {
    let work = tempfile::tempdir()?;
    std::os::unix::fs::symlink("config.md", work.path().join("AGENTS.md"))?;
    let args = ["--path", "config.md", "--harness", "agents"];
    refused_unchanged(work.path(), work.path(), &args, UNSAFE)
}

/// Review round 2: publishing the config gives `AGENTS.override.md` text, so Codex would
/// pick the config as its steering file.
#[test]
fn a_config_that_becomes_the_codex_override_leaves_the_tree_unchanged() -> TestResult {
    let work = tempfile::tempdir()?;
    let args = ["--path", "AGENTS.override.md", "--harness", "codex"];
    refused_unchanged(work.path(), work.path(), &args, UNSAFE)
}

/// Review round 3: OMP's steering file and its kept skill both link to the missing
/// `AGENTS.md` that the agents harness creates.
#[cfg(unix)]
#[test]
fn kept_omp_files_linked_to_a_missing_agents_md_leave_the_tree_unchanged() -> TestResult {
    let work = tempfile::tempdir()?;
    let skill_dir = work.path().join(".omp/skills/slopvac-prose");
    fs::create_dir_all(&skill_dir)?;
    std::os::unix::fs::symlink("../AGENTS.md", work.path().join(".omp/AGENTS.md"))?;
    std::os::unix::fs::symlink("../../../AGENTS.md", skill_dir.join("SKILL.md"))?;
    let args = ["--no-skills", "--harness", "agents", "--harness", "omp"];
    refused_unchanged(work.path(), work.path(), &args, UNSAFE)
}

/// Review round 4: the kept skill links by an absolute path to the missing `AGENTS.md`.
#[cfg(unix)]
#[test]
fn a_kept_skill_absolutely_linked_to_a_missing_agents_md_leaves_the_tree_unchanged() -> TestResult {
    let work = tempfile::tempdir()?;
    let skill_dir = work.path().join(".agents/skills/slopvac-prose");
    fs::create_dir_all(&skill_dir)?;
    std::os::unix::fs::symlink(work.path().join("AGENTS.md"), skill_dir.join("SKILL.md"))?;
    let args = [
        "--no-skills",
        "--harness",
        "agents",
        "--harness",
        "opencode",
    ];
    refused_unchanged(work.path(), work.path(), &args, UNSAFE)
}

/// Review round 5: the kept skill directory links by an absolute path to a sibling
/// directory outside the project, whose `SKILL.md` links back to the missing `AGENTS.md`.
#[cfg(unix)]
#[test]
fn a_two_link_chain_through_a_sibling_directory_leaves_both_trees_unchanged() -> TestResult {
    let outer = tempfile::tempdir()?;
    let project = outer.path().join("project");
    let sibling = outer.path().join("sibling");
    fs::create_dir_all(project.join(".agents/skills"))?;
    fs::create_dir(&sibling)?;
    std::os::unix::fs::symlink(project.join("AGENTS.md"), sibling.join("SKILL.md"))?;
    std::os::unix::fs::symlink(&sibling, project.join(".agents/skills/slopvac-prose"))?;
    let args = [
        "--no-skills",
        "--harness",
        "agents",
        "--harness",
        "opencode",
    ];
    refused_unchanged(&project, outer.path(), &args, UNSAFE)
}

/// Codex's override links, dangling, to the skill that Claude writes first. After Claude's
/// install Codex would pick that skill as its steering file and append the block to it.
#[cfg(unix)]
#[test]
fn a_codex_override_linked_to_an_earlier_harness_skill_leaves_the_tree_unchanged() -> TestResult {
    let work = tempfile::tempdir()?;
    std::os::unix::fs::symlink(
        ".claude/skills/slopvac-prose/SKILL.md",
        work.path().join("AGENTS.override.md"),
    )?;
    let args = ["--harness", "claude", "--harness", "codex"];
    refused_unchanged(work.path(), work.path(), &args, UNSAFE)
}

/// A config name that differs from the steering file only in case is one file on a
/// case-insensitive file system, so `init` refuses it on every file system.
#[test]
fn a_config_named_like_the_steering_file_in_another_case_leaves_the_tree_unchanged() -> TestResult {
    let work = tempfile::tempdir()?;
    let args = ["--path", "agents.md", "--harness", "agents"];
    refused_unchanged(work.path(), work.path(), &args, UNSAFE)
}

/// A steering file that links to another harness's skill spelled in another case.
#[cfg(unix)]
#[test]
fn a_steering_file_linked_to_a_skill_in_another_case_leaves_the_tree_unchanged() -> TestResult {
    let work = tempfile::tempdir()?;
    std::os::unix::fs::symlink(
        ".claude/skills/slopvac-prose/skill.md",
        work.path().join("AGENTS.md"),
    )?;
    let args = ["--harness", "agents", "--harness", "claude"];
    refused_unchanged(work.path(), work.path(), &args, UNSAFE)
}

/// Review round 6: full case folding makes `ſ` an `s`, so `AGENTſ.md` is `AGENTS.md` on a
/// case-folding file system such as ext4 with casefold, and `init` refuses it on every file
/// system.
#[test]
fn a_config_named_like_the_steering_file_by_case_folding_leaves_the_tree_unchanged() -> TestResult {
    let work = tempfile::tempdir()?;
    let args = ["--path", "AGENTſ.md", "--harness", "agents"];
    refused_unchanged(work.path(), work.path(), &args, UNSAFE)
}

/// Review round 6: the two steering files link to the missing `mid.md` and `mid.md/child.md`,
/// so once the agents harness writes `mid.md` the Claude write lands below a file. Neither
/// target is near the config, so only the written-target ancestor rule refuses.
#[cfg(unix)]
#[test]
fn a_steering_file_below_another_written_target_leaves_the_tree_unchanged() -> TestResult {
    let work = tempfile::tempdir()?;
    std::os::unix::fs::symlink("mid.md", work.path().join("AGENTS.md"))?;
    std::os::unix::fs::symlink("mid.md/child.md", work.path().join("CLAUDE.md"))?;
    let args = ["--no-skills", "--harness", "agents", "--harness", "claude"];
    refused_unchanged(work.path(), work.path(), &args, UNSAFE)
}

/// Review round 6: in a project root of 4,072 bytes the config and steering paths stay under
/// Linux's `PATH_MAX`, but the absolute path of OMP's kept skill does not. The layout is that
/// of `kept_omp_files_linked_to_a_missing_agents_md_leave_the_tree_unchanged`. A lookup that
/// fails for a reason other than a missing name refuses before any write, rather than take
/// the kept skill for no link. The project is built and compared at a short path and moved
/// deep only for the run, since the test cannot reach the skill there by an absolute path.
#[cfg(target_os = "linux")]
#[test]
fn a_kept_skill_past_path_max_leaves_the_tree_unchanged() -> TestResult {
    const ROOT_LEN: usize = 4072;
    let outer = tempfile::tempdir()?;
    let shallow = outer.path().join("p");
    let skill_dir = shallow.join(".omp/skills/slopvac-prose");
    fs::create_dir_all(&skill_dir)?;
    std::os::unix::fs::symlink("../AGENTS.md", shallow.join(".omp/AGENTS.md"))?;
    std::os::unix::fs::symlink("../../../AGENTS.md", skill_dir.join("SKILL.md"))?;
    let before = tree(&shallow)?;
    let mut parent = outer.path().to_path_buf();
    while ROOT_LEN - parent.as_os_str().len() > 256 {
        parent.push("d".repeat(200));
    }
    fs::create_dir_all(&parent)?;
    let root = parent.join("p".repeat(ROOT_LEN - parent.as_os_str().len() - 1));
    assert_eq!(root.as_os_str().len(), ROOT_LEN);
    fs::rename(&shallow, &root)?;
    slopvac(&root)
        .args([
            "init",
            "--no-skills",
            "--harness",
            "agents",
            "--harness",
            "omp",
        ])
        .assert()
        .code(2)
        .stdout("")
        .stderr(predicate::str::starts_with("error[setup-io]: "));
    fs::rename(&root, &shallow)?;
    assert_eq!(tree(&shallow)?, before);
    Ok(())
}

/// Review round 6: each harness gets setup's own checks before the batch comparison, so an
/// existing `AGENTS.md` that is not UTF-8 and is also `--path` refuses with setup's code.
#[test]
fn a_config_that_is_a_steering_file_not_in_utf8_keeps_the_setup_code() -> TestResult {
    let work = tempfile::tempdir()?;
    fs::write(work.path().join("AGENTS.md"), b"\xff\n")?;
    let args = ["--path", "AGENTS.md", "--harness", "agents"];
    refused_unchanged(work.path(), work.path(), &args, "steering-not-utf8")
}
