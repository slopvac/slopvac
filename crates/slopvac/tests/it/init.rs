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

#[test]
fn a_refusal_by_a_later_harness_leaves_the_config_and_every_steering_file_unwritten() {
    let work = tempfile::tempdir().unwrap();
    let broken = "<!-- slopvac:begin -->\n";
    fs::write(work.path().join("AGENTS.md"), broken).unwrap();
    let before = tree(work.path());
    slopvac(work.path())
        .args(["init", "--harness", "claude", "--harness", "agents"])
        .assert()
        .code(2)
        .stderr(predicate::str::starts_with("error[steering-malformed]: "));
    assert_eq!(tree(work.path()), before);
}

/// Every entry under `root` with its type and contents: a file's bytes, a link's target, and
/// a directory with no entries as its own row, so a leftover temporary file or empty
/// directory shows.
fn tree(root: &Path) -> Vec<(String, &'static str, Vec<u8>)> {
    fn walk(dir: &Path, root: &Path, out: &mut Vec<(String, &'static str, Vec<u8>)>) {
        let mut entries: Vec<_> = fs::read_dir(dir).unwrap().map(|e| e.unwrap()).collect();
        entries.sort_by_key(fs::DirEntry::file_name);
        for e in entries {
            let rel = e.path().strip_prefix(root).unwrap().display().to_string();
            let meta = fs::symlink_metadata(e.path()).unwrap();
            if meta.is_dir() {
                out.push((rel, "dir", Vec::new()));
                walk(&e.path(), root, out);
            } else if meta.is_symlink() {
                let to = fs::read_link(e.path()).unwrap();
                out.push((rel, "link", to.display().to_string().into_bytes()));
            } else {
                out.push((rel, "file", fs::read(e.path()).unwrap()));
            }
        }
    }
    let mut out = Vec::new();
    walk(root, root, &mut out);
    out
}

#[test]
fn a_config_path_where_a_harness_needs_a_directory_is_refused_before_any_write() {
    // The second case puts the project in a directory that does not exist yet.
    for path in [".omp", "new/.omp"] {
        let work = tempfile::tempdir().unwrap();
        fs::write(work.path().join("README.md"), "# x\n").unwrap();
        let before = tree(work.path());
        slopvac(work.path())
            .args(["init", "--path", path, "--harness", "agents", "--harness", "omp"])
            .assert()
            .code(2)
            .stdout("")
            .stderr(format!(
                "error[usage]: {path} cannot be a file: harness omp writes {path}/AGENTS.md under it.\n"
            ));
        assert_eq!(tree(work.path()), before, "{path}");
    }
}

#[test]
fn a_config_path_that_a_harness_writes_is_refused_before_any_write() {
    let work = tempfile::tempdir().unwrap();
    fs::write(work.path().join("README.md"), "# x\n").unwrap();
    let before = tree(work.path());
    slopvac(work.path())
        .args(["init", "--path", "AGENTS.md", "--harness", "agents"])
        .assert()
        .code(2)
        .stdout("")
        .stderr("error[usage]: --path AGENTS.md is a file that harness agents writes.\n");
    assert_eq!(tree(work.path()), before);
}

/// Run `init` with `args` in `work`, and require a usage refusal with `stderr` that leaves
/// the tree as it was: bytes, entry types, link targets and directories.
fn refused_before_any_write(work: &Path, args: &[&str], stderr: &str) {
    let before = tree(work);
    slopvac(work)
        .arg("init")
        .args(args)
        .assert()
        .code(2)
        .stdout("")
        .stderr(format!("error[usage]: {stderr}\n"));
    assert_eq!(tree(work), before, "{args:?}");
}

#[cfg(unix)]
#[test]
fn a_harness_directory_linked_to_the_new_config_is_refused_before_any_write() {
    let work = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink("target.md", work.path().join(".omp")).unwrap();
    refused_before_any_write(
        work.path(),
        &["--path", "target.md", "--harness", "agents", "--harness", "omp"],
        "target.md cannot be a file: harness omp writes .omp/AGENTS.md under it.",
    );
}

#[cfg(unix)]
#[test]
fn a_steering_file_linked_to_the_new_config_is_refused_before_any_write() {
    let work = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink("config.md", work.path().join("AGENTS.md")).unwrap();
    refused_before_any_write(
        work.path(),
        &["--path", "config.md", "--harness", "agents"],
        "--path config.md is a file that harness agents writes.",
    );
}

/// Publishing `AGENTS.override.md` as the config gives it text, so Codex would read the
/// config as its steering file. The plan must see that before the config is written.
#[rstest::rstest]
#[case::empty_project(None, &[])]
#[case::empty_override_with_force(Some(""), &["--force"])]
fn a_config_that_becomes_the_codex_override_is_refused_before_any_write(
    #[case] existing: Option<&str>,
    #[case] extra: &[&str],
) {
    let work = tempfile::tempdir().unwrap();
    if let Some(text) = existing {
        fs::write(work.path().join("AGENTS.override.md"), text).unwrap();
    }
    let mut args = vec!["--path", "AGENTS.override.md", "--harness", "codex"];
    args.extend_from_slice(extra);
    refused_before_any_write(
        work.path(),
        &args,
        "--path AGENTS.override.md is a file that harness codex writes.",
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

        /// Compat: opt:init:--path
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

        /// Compat: opt:init:--no-skills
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
