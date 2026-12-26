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
        &[
            "--path",
            "target.md",
            "--harness",
            "agents",
            "--harness",
            "omp",
        ],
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

#[cfg(unix)]
#[test]
fn a_steering_file_that_is_another_harness_skill_is_refused_before_any_write() {
    let work = tempfile::tempdir().unwrap();
    let skill = ".agents/skills/slopvac-prose/SKILL.md";
    std::os::unix::fs::symlink(skill, work.path().join("CLAUDE.md")).unwrap();
    refused_before_any_write(
        work.path(),
        &["--harness", "claude", "--harness", "agents"],
        &format!(
            "CLAUDE.md and {skill} are one file: harness claude writes it as its steering \
             file and harness agents as its skill."
        ),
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

/// One cross-destination layout: the tree before the run, the command, and the outcome.
#[cfg(unix)]
struct Layout {
    /// Regular files and their text.
    files: &'static [(&'static str, &'static str)],
    /// Directories, created before the files and links.
    dirs: &'static [&'static str],
    /// Symlinks, `(link, target)`; a target may dangle.
    links: &'static [(&'static str, &'static str)],
    /// Hard links, `(new name, existing file)`.
    hard: &'static [(&'static str, &'static str)],
    /// The arguments after `slopvac`.
    args: &'static [&'static str],
    /// The config the command publishes or keeps, when it has one.
    config: Option<&'static str>,
    /// `None` for success; else the code in `error[<code>]`, with exit 2.
    refused: Option<&'static str>,
    /// The steering files a successful run writes, none of which may be the config.
    steering: &'static [&'static str],
}

/// Each layout: a refusal exits 2 with its code and leaves the tree as it was (bytes, entry
/// types, link targets, directories, no temporary file); a success leaves no Markdown block
/// in the config, and no steering file is the config. A refused layout may hold such an
/// alias already; the unchanged tree shows that the run added nothing.
#[cfg(unix)]
#[rstest::rstest]
#[case::all_shared_harnesses_on_an_empty_tree(Layout { files: &[], dirs: &[], links: &[], hard: &[],
    args: &["init", "--harness", "agents", "--harness", "codex", "--harness", "pi", "--harness", "opencode", "--harness", "omp", "--harness", "claude", "--harness", "kiro"],
    config: Some("slopvac.toml"), refused: None, steering: &["AGENTS.md", "CLAUDE.md", ".omp/AGENTS.md", ".kiro/steering/slopvac.md"] })]
#[case::harness_dir_linked_to_the_new_config(Layout { files: &[], dirs: &[], links: &[(".omp", "target.md")], hard: &[],
    args: &["init", "--path", "target.md", "--harness", "agents", "--harness", "omp"],
    config: Some("target.md"), refused: Some("usage"), steering: &[] })]
#[case::steering_linked_to_the_new_config(Layout { files: &[], dirs: &[], links: &[("AGENTS.md", "config.md")], hard: &[],
    args: &["init", "--path", "config.md", "--harness", "agents"],
    config: Some("config.md"), refused: Some("usage"), steering: &[] })]
#[case::steering_linked_to_a_kept_config(Layout { files: &[("config.md", "[rules]\n")], dirs: &[], links: &[("AGENTS.md", "config.md")], hard: &[],
    args: &["init", "--path", "config.md", "--harness", "agents"],
    config: Some("config.md"), refused: Some("usage"), steering: &[] })]
#[case::steering_linked_to_a_forced_config(Layout { files: &[("config.md", "[rules]\n")], dirs: &[], links: &[("AGENTS.md", "config.md")], hard: &[],
    args: &["init", "--force", "--path", "config.md", "--harness", "agents"],
    config: Some("config.md"), refused: Some("usage"), steering: &[] })]
#[case::link_chain_to_the_default_config(Layout { files: &[], dirs: &[], links: &[("AGENTS.md", "a.md"), ("a.md", "b.md"), ("b.md", "slopvac.toml")], hard: &[],
    args: &["init", "--harness", "agents"],
    config: Some("slopvac.toml"), refused: Some("steering-unsafe-target"), steering: &[] })]
#[case::harness_dir_linked_to_another_harness_dir(Layout { files: &[], dirs: &[".claude"], links: &[(".omp", ".claude")], hard: &[],
    args: &["init", "--harness", "omp", "--harness", "claude"],
    config: Some("slopvac.toml"), refused: None, steering: &[".omp/AGENTS.md", "CLAUDE.md"] })]
#[case::harness_dir_linked_to_another_steering_file(Layout { files: &[], dirs: &[], links: &[(".omp", "CLAUDE.md")], hard: &[],
    args: &["init", "--harness", "claude", "--harness", "omp"],
    config: Some("slopvac.toml"), refused: Some("usage"), steering: &[] })]
#[case::steering_linked_to_another_harness_skill(Layout { files: &[], dirs: &[".omp"], links: &[(".omp/AGENTS.md", "../.agents/skills/slopvac-prose/SKILL.md")], hard: &[],
    args: &["init", "--harness", "agents", "--harness", "omp"],
    config: Some("slopvac.toml"), refused: Some("usage"), steering: &[] })]
#[case::claude_steering_linked_to_the_shared_skill(Layout { files: &[], dirs: &[], links: &[("CLAUDE.md", ".agents/skills/slopvac-prose/SKILL.md")], hard: &[],
    args: &["init", "--harness", "claude", "--harness", "agents"],
    config: Some("slopvac.toml"), refused: Some("usage"), steering: &[] })]
#[case::config_named_as_a_harness_dir_in_another_case(Layout { files: &[], dirs: &[], links: &[], hard: &[],
    args: &["init", "--path", ".OMP", "--harness", "omp"],
    config: Some(".OMP"), refused: Some("usage"), steering: &[] })]
#[case::config_named_as_a_steering_file_in_another_case(Layout { files: &[], dirs: &[], links: &[], hard: &[],
    args: &["init", "--path", "agents.md", "--harness", "agents"],
    config: Some("agents.md"), refused: Some("usage"), steering: &[] })]
#[case::config_equal_to_a_steering_file(Layout { files: &[], dirs: &[], links: &[], hard: &[],
    args: &["init", "--path", "CLAUDE.md", "--harness", "claude"],
    config: Some("CLAUDE.md"), refused: Some("usage"), steering: &[] })]
#[case::config_inside_a_harness_dir(Layout { files: &[], dirs: &[".omp"], links: &[], hard: &[],
    args: &["init", "--path", ".omp/slopvac.toml", "--harness", "omp"],
    config: Some(".omp/slopvac.toml"), refused: None, steering: &[".omp/.omp/AGENTS.md"] })]
#[case::config_as_a_harness_dir_in_a_new_nested_project(Layout { files: &[], dirs: &[], links: &[], hard: &[],
    args: &["init", "--path", "a/b/.omp", "--harness", "omp"],
    config: Some("a/b/.omp"), refused: Some("usage"), steering: &[] })]
#[case::config_becomes_the_codex_override(Layout { files: &[], dirs: &[], links: &[], hard: &[],
    args: &["init", "--path", "AGENTS.override.md", "--harness", "codex"],
    config: Some("AGENTS.override.md"), refused: Some("usage"), steering: &[] })]
#[case::forced_config_over_an_empty_codex_override(Layout { files: &[("AGENTS.override.md", "")], dirs: &[], links: &[], hard: &[],
    args: &["init", "--force", "--path", "AGENTS.override.md", "--harness", "codex"],
    config: Some("AGENTS.override.md"), refused: Some("usage"), steering: &[] })]
#[case::kept_config_that_is_the_codex_override(Layout { files: &[("AGENTS.override.md", "# local\n")], dirs: &[], links: &[], hard: &[],
    args: &["init", "--path", "AGENTS.override.md", "--harness", "codex"],
    config: Some("AGENTS.override.md"), refused: Some("usage"), steering: &[] })]
#[case::codex_override_linked_to_the_new_config(Layout { files: &[], dirs: &[], links: &[("AGENTS.override.md", "slopvac.toml")], hard: &[],
    args: &["init", "--harness", "codex"],
    config: Some("slopvac.toml"), refused: Some("steering-unsafe-target"), steering: &[] })]
#[case::claude_steering_linked_to_the_codex_override(Layout { files: &[], dirs: &[], links: &[("CLAUDE.md", "AGENTS.override.md")], hard: &[],
    args: &["init", "--harness", "claude", "--harness", "codex"],
    config: Some("slopvac.toml"), refused: Some("usage"), steering: &[] })]
#[case::kiro_dir_linked_to_the_new_config(Layout { files: &[], dirs: &[], links: &[(".kiro", "slopvac.toml")], hard: &[],
    args: &["init", "--harness", "kiro"],
    config: Some("slopvac.toml"), refused: Some("usage"), steering: &[] })]
#[case::directory_at_a_steering_file(Layout { files: &[], dirs: &[".omp/AGENTS.md"], links: &[], hard: &[],
    args: &["init", "--harness", "agents", "--harness", "omp"],
    config: Some("slopvac.toml"), refused: Some("steering-unsafe-target"), steering: &[] })]
#[case::directory_at_a_skill_file(Layout { files: &[], dirs: &[".claude/skills/slopvac-prose/SKILL.md"], links: &[], hard: &[],
    args: &["init", "--harness", "agents", "--harness", "claude"],
    config: Some("slopvac.toml"), refused: Some("steering-unsafe-target"), steering: &[] })]
#[case::regular_file_as_a_harness_dir(Layout { files: &[(".omp", "x\n")], dirs: &[], links: &[], hard: &[],
    args: &["init", "--harness", "agents", "--harness", "omp"],
    config: Some("slopvac.toml"), refused: Some("setup-io"), steering: &[] })]
#[case::config_hard_linked_to_a_steering_file(Layout { files: &[("AGENTS.md", "# a\n")], dirs: &[], links: &[], hard: &[("slopvac.toml", "AGENTS.md")],
    args: &["init", "--harness", "agents"],
    config: Some("slopvac.toml"), refused: Some("steering-unsafe-target"), steering: &[] })]
#[case::forced_config_hard_linked_to_a_steering_file(Layout { files: &[("AGENTS.md", "# a\n")], dirs: &[], links: &[], hard: &[("slopvac.toml", "AGENTS.md")],
    args: &["init", "--force", "--harness", "agents"],
    config: Some("slopvac.toml"), refused: Some("steering-unsafe-target"), steering: &[] })]
#[case::config_path_that_is_a_link(Layout { files: &[], dirs: &[], links: &[("slopvac.toml", "AGENTS.md")], hard: &[],
    args: &["init", "--harness", "agents"],
    config: None, refused: Some("output-failed"), steering: &[] })]
#[case::skip_agents_with_a_steering_link_to_the_config(Layout { files: &[], dirs: &[], links: &[("AGENTS.md", "slopvac.toml")], hard: &[],
    args: &["init", "--skip-agents"],
    config: Some("slopvac.toml"), refused: None, steering: &[] })]
#[case::remove_through_a_steering_link_to_the_config(Layout { files: &[("slopvac.toml", "schema_version = 3\n")], dirs: &[], links: &[("AGENTS.md", "slopvac.toml")], hard: &[],
    args: &["setup", "agents", "--remove"],
    config: Some("slopvac.toml"), refused: Some("steering-unsafe-target"), steering: &[] })]
#[case::remove_with_the_skill_linked_to_the_steering_file(Layout { files: &[("AGENTS.md", "# a\n")], dirs: &[".agents/skills/slopvac-prose"], links: &[(".agents/skills/slopvac-prose/SKILL.md", "../../../AGENTS.md")], hard: &[],
    args: &["setup", "agents", "--remove"],
    config: None, refused: Some("steering-unsafe-target"), steering: &[] })]
fn a_cross_destination_layout_writes_all_or_nothing(#[case] layout: Layout) {
    let work = tempfile::tempdir().unwrap();
    let root = work.path();
    for dir in layout.dirs {
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    for (file, text) in layout.files {
        fs::write(root.join(file), text).unwrap();
    }
    for (link, to) in layout.links {
        std::os::unix::fs::symlink(to, root.join(link)).unwrap();
    }
    for (new, existing) in layout.hard {
        fs::hard_link(root.join(existing), root.join(new)).unwrap();
    }
    let before = tree(root);
    let out = slopvac(root).args(layout.args).output().expect("run");
    let stderr = String::from_utf8_lossy(&out.stderr);
    match layout.refused {
        Some(code) => {
            assert_eq!(out.status.code(), Some(2), "{stderr}");
            assert!(stderr.starts_with(&format!("error[{code}]: ")), "{stderr}");
            assert_eq!(tree(root), before);
            return;
        }
        None => assert_eq!(out.status.code(), Some(0), "{stderr}"),
    }
    let config = root.join(layout.config.expect("a run that writes has a config"));
    let text = fs::read_to_string(&config).unwrap();
    assert!(
        !text.contains("slopvac:begin"),
        "Markdown in the config: {text}"
    );
    let config_meta = fs::metadata(&config).unwrap();
    for steering in layout.steering {
        if let Ok(meta) = fs::metadata(root.join(steering)) {
            assert!(
                !slopvac_fs::same_file(&meta, &config_meta),
                "{steering} is the config"
            );
        }
    }
}

/// What a file holds after a run of [`Totality`] that writes.
#[cfg(unix)]
#[derive(Clone, Copy, Debug)]
enum Holds {
    /// The config a fresh `init` publishes.
    Config,
    /// The skill a fresh `init` writes.
    Skill,
    /// This text with the steering block that `init` merges into it.
    Steered(Option<&'static str>),
}

/// The outcome of a [`Totality`] layout.
#[cfg(unix)]
#[derive(Clone, Copy, Debug)]
enum Want {
    /// Exit 2 with `error[<code>]: <message>` (the message after the code), the tree unchanged.
    Refused(&'static str, &'static str),
    /// Exit 0; these files are new or changed, with exactly this content, and every other entry
    /// before the run is unchanged.
    Wrote(&'static [(&'static str, Holds)]),
}

/// A layout for the totality of the init plan: dangling and live links, kept skills, case
/// variants and link chains.
#[cfg(unix)]
#[derive(Clone, Copy, Debug)]
struct Totality {
    /// Directories, created first.
    dirs: &'static [&'static str],
    /// Regular files and their text.
    files: &'static [(&'static str, &'static str)],
    /// Symlinks, `(link, target)`, created last.
    links: &'static [(&'static str, &'static str)],
    /// The arguments after `slopvac`.
    args: &'static [&'static str],
    /// What the run must do.
    want: Want,
}

/// The bytes `init --harness agents` leaves at `rel` in a project that holds only
/// `AGENTS.md` with `existing`: the reference each [`Holds`] names.
#[cfg(unix)]
fn reference(existing: Option<&str>, rel: &str) -> Vec<u8> {
    let work = tempfile::tempdir().unwrap();
    if let Some(text) = existing {
        fs::write(work.path().join("AGENTS.md"), text).unwrap();
    }
    slopvac(work.path())
        .args(["init", "--harness", "agents"])
        .assert()
        .code(0);
    fs::read(work.path().join(rel)).unwrap()
}

#[cfg(unix)]
const SKILL: &str = ".agents/skills/slopvac-prose/SKILL.md";

#[cfg(unix)]
#[rstest::rstest]
#[case::claude_linked_to_existing_agents_md(Totality { dirs: &[], files: &[("AGENTS.md", "# p\n")], links: &[("CLAUDE.md", "AGENTS.md")],
    args: &["init", "--harness", "claude", "--harness", "agents"],
    want: Want::Wrote(&[("AGENTS.md", Holds::Steered(Some("# p\n"))), ("slopvac.toml", Holds::Config), (SKILL, Holds::Skill), (".claude/skills/slopvac-prose/SKILL.md", Holds::Skill)]) })]
#[case::claude_linked_to_missing_agents_md(Totality { dirs: &[], files: &[], links: &[("CLAUDE.md", "AGENTS.md")],
    args: &["init", "--harness", "claude", "--harness", "agents"],
    want: Want::Refused("usage", "CLAUDE.md is a symlink to a missing file, on the way to CLAUDE.md; fix or remove it, then run init again.") })]
#[case::kept_omp_skill_and_steering_linked_to_missing_agents_md(Totality { dirs: &[".omp/skills/slopvac-prose"], files: &[], links: &[(".omp/AGENTS.md", "../AGENTS.md"), (".omp/skills/slopvac-prose/SKILL.md", "../../../AGENTS.md")],
    args: &["init", "--no-skills", "--harness", "agents", "--harness", "omp"],
    want: Want::Refused("usage", "AGENTS.md and .omp/skills/slopvac-prose/SKILL.md are one file: harness agents writes it as its steering file and harness omp as its skill.") })]
#[case::kept_omp_skill_linked_to_missing_agents_md(Totality { dirs: &[".omp/skills/slopvac-prose"], files: &[], links: &[(".omp/skills/slopvac-prose/SKILL.md", "../../../AGENTS.md")],
    args: &["init", "--no-skills", "--harness", "agents", "--harness", "omp"],
    want: Want::Refused("usage", "AGENTS.md and .omp/skills/slopvac-prose/SKILL.md are one file: harness agents writes it as its steering file and harness omp as its skill.") })]
#[case::kept_omp_skill_linked_to_existing_agents_md(Totality { dirs: &[".omp/skills/slopvac-prose"], files: &[("AGENTS.md", "# p\n")], links: &[(".omp/skills/slopvac-prose/SKILL.md", "../../../AGENTS.md")],
    args: &["init", "--no-skills", "--harness", "agents", "--harness", "omp"],
    want: Want::Refused("usage", "AGENTS.md and .omp/skills/slopvac-prose/SKILL.md are one file: harness agents writes it as its steering file and harness omp as its skill.") })]
#[case::kept_skill_linked_to_a_missing_file(Totality { dirs: &[".omp/skills/slopvac-prose"], files: &[], links: &[(".omp/skills/slopvac-prose/SKILL.md", "gone.md")],
    args: &["init", "--no-skills", "--harness", "omp"],
    want: Want::Refused("usage", ".omp/skills/slopvac-prose/SKILL.md is a symlink to a missing file, on the way to .omp/skills/slopvac-prose/SKILL.md; fix or remove it, then run init again.") })]
#[case::kept_skill_linked_to_its_own_file(Totality { dirs: &[".omp/skills/slopvac-prose"], files: &[(".omp/skills/slopvac-prose/real.md", "x\n")], links: &[(".omp/skills/slopvac-prose/SKILL.md", "real.md")],
    args: &["init", "--no-skills", "--harness", "omp"],
    want: Want::Wrote(&[(".omp/AGENTS.md", Holds::Steered(None)), ("slopvac.toml", Holds::Config)]) })]
#[case::kept_skill_linked_to_the_new_config(Totality { dirs: &[".agents/skills/slopvac-prose"], files: &[], links: &[(SKILL, "../../../slopvac.toml")],
    args: &["init", "--no-skills", "--harness", "agents"],
    want: Want::Refused("usage", ".agents/skills/slopvac-prose/SKILL.md is a symlink to a missing file, on the way to .agents/skills/slopvac-prose/SKILL.md; fix or remove it, then run init again.") })]
#[case::claude_linked_to_a_missing_lowercase_override(Totality { dirs: &[], files: &[("AGENTS.md", "# p\n")], links: &[("CLAUDE.md", "agents.override.md")],
    args: &["init", "--harness", "claude", "--harness", "codex"],
    want: Want::Refused("usage", "CLAUDE.md is a symlink to a missing file, on the way to CLAUDE.md; fix or remove it, then run init again.") })]
#[case::claude_linked_to_an_existing_lowercase_override(Totality { dirs: &[], files: &[("AGENTS.md", "# p\n"), ("agents.override.md", "")], links: &[("CLAUDE.md", "agents.override.md")],
    args: &["init", "--harness", "claude", "--harness", "codex"],
    want: Want::Wrote(&[("AGENTS.md", Holds::Steered(Some("# p\n"))), ("agents.override.md", Holds::Steered(Some(""))), ("slopvac.toml", Holds::Config), (SKILL, Holds::Skill), (".claude/skills/slopvac-prose/SKILL.md", Holds::Skill)]) })]
#[case::codex_override_linked_to_a_missing_file(Totality { dirs: &[], files: &[("AGENTS.md", "# p\n")], links: &[("AGENTS.override.md", "gone.md")],
    args: &["init", "--harness", "codex"],
    want: Want::Refused("usage", "AGENTS.override.md is a symlink to a missing file, on the way to AGENTS.override.md; fix or remove it, then run init again.") })]
#[case::codex_override_linked_to_an_empty_file(Totality { dirs: &[], files: &[("AGENTS.md", "# p\n"), ("empty.md", "")], links: &[("AGENTS.override.md", "empty.md")],
    args: &["init", "--harness", "codex"],
    want: Want::Wrote(&[("AGENTS.md", Holds::Steered(Some("# p\n"))), ("slopvac.toml", Holds::Config), (SKILL, Holds::Skill)]) })]
#[case::codex_override_linked_to_agents_md(Totality { dirs: &[], files: &[("AGENTS.md", "# p\n")], links: &[("AGENTS.override.md", "AGENTS.md")],
    args: &["init", "--harness", "codex"],
    want: Want::Wrote(&[("AGENTS.md", Holds::Steered(Some("# p\n"))), ("slopvac.toml", Holds::Config), (SKILL, Holds::Skill)]) })]
#[case::config_named_as_the_override_in_lowercase(Totality { dirs: &[], files: &[("AGENTS.md", "# p\n")], links: &[],
    args: &["init", "--path", "agents.override.md", "--harness", "codex"],
    want: Want::Refused("usage", "--path agents.override.md is a file that harness codex writes.") })]
#[case::live_link_chain(Totality { dirs: &[], files: &[("b.md", "# b\n")], links: &[("AGENTS.md", "a.md"), ("a.md", "b.md")],
    args: &["init", "--harness", "agents"],
    want: Want::Wrote(&[("b.md", Holds::Steered(Some("# b\n"))), ("slopvac.toml", Holds::Config), (SKILL, Holds::Skill)]) })]
#[case::link_chain_with_a_missing_end(Totality { dirs: &[], files: &[], links: &[("AGENTS.md", "a.md"), ("a.md", "b.md")],
    args: &["init", "--harness", "agents"],
    want: Want::Refused("usage", "AGENTS.md is a symlink to a missing file, on the way to AGENTS.md; fix or remove it, then run init again.") })]
#[case::harness_dir_linked_to_a_missing_dir(Totality { dirs: &[], files: &[], links: &[(".omp", "gone")],
    args: &["init", "--harness", "omp"],
    want: Want::Refused("usage", ".omp is a symlink to a missing file, on the way to .omp/AGENTS.md; fix or remove it, then run init again.") })]
#[case::harness_dir_linked_to_a_live_dir(Totality { dirs: &["real"], files: &[], links: &[(".omp", "real")],
    args: &["init", "--harness", "omp"],
    want: Want::Wrote(&[("real/AGENTS.md", Holds::Steered(None)), ("real/skills/slopvac-prose/SKILL.md", Holds::Skill), ("slopvac.toml", Holds::Config)]) })]
#[case::dangling_steering_under_a_live_dir_link(Totality { dirs: &["real"], files: &[], links: &[(".omp", "real"), ("real/AGENTS.md", "gone.md")],
    args: &["init", "--harness", "omp"],
    want: Want::Refused("usage", "real/AGENTS.md is a symlink to a missing file, on the way to .omp/AGENTS.md; fix or remove it, then run init again.") })]
#[case::kept_reviewer_agent_linked_to_a_missing_file(Totality { dirs: &[".claude/agents"], files: &[], links: &[(".claude/agents/slopvac-reviewer.md", "gone.md")],
    args: &["init", "--harness", "claude"],
    want: Want::Refused("usage", ".claude/agents/slopvac-reviewer.md is a symlink to a missing file, on the way to .claude/agents/slopvac-reviewer.md; fix or remove it, then run init again.") })]
#[case::kiro_dir_linked_to_a_missing_dir(Totality { dirs: &[], files: &[], links: &[(".kiro", "gone")],
    args: &["init", "--harness", "kiro"],
    want: Want::Refused("usage", ".kiro is a symlink to a missing file, on the way to .kiro/steering/slopvac.md; fix or remove it, then run init again.") })]
#[case::dangling_link_of_a_harness_not_chosen(Totality { dirs: &[], files: &[], links: &[("CLAUDE.md", "gone.md")],
    args: &["init", "--harness", "agents"],
    want: Want::Wrote(&[("AGENTS.md", Holds::Steered(None)), ("slopvac.toml", Holds::Config), (SKILL, Holds::Skill)]) })]
#[case::steering_linked_out_of_the_project(Totality { dirs: &[], files: &[], links: &[("AGENTS.md", "/nonexistent-slopvac/x.md")],
    args: &["init", "--harness", "agents"],
    want: Want::Refused("steering-unsafe-target", "") })]
#[case::kept_skills_of_two_sharing_harnesses(Totality { dirs: &[], files: &[], links: &[],
    args: &["init", "--no-skills", "--harness", "agents", "--harness", "codex"],
    want: Want::Wrote(&[("AGENTS.md", Holds::Steered(None)), ("slopvac.toml", Holds::Config)]) })]
#[case::remove_through_a_dangling_steering_link(Totality { dirs: &[], files: &[], links: &[("AGENTS.md", "gone.md")],
    args: &["setup", "agents", "--remove"],
    want: Want::Wrote(&[]) })]
#[case::remove_through_a_live_link_without_a_block(Totality { dirs: &[], files: &[("real.md", "# p\n")], links: &[("AGENTS.md", "real.md")],
    args: &["setup", "agents", "--remove"],
    want: Want::Wrote(&[]) })]
#[case::kept_skill_absolutely_linked_to_missing_agents_md(Totality { dirs: &[".agents/skills/slopvac-prose"], files: &[], links: &[(SKILL, "{root}/AGENTS.md")],
    args: &["init", "--no-skills", "--harness", "agents", "--harness", "opencode"],
    want: Want::Refused("usage", ".agents/skills/slopvac-prose/SKILL.md is a symlink to a missing file, on the way to .agents/skills/slopvac-prose/SKILL.md; fix or remove it, then run init again.") })]
#[case::kept_skill_absolutely_linked_out_of_the_project_to_a_missing_file(Totality { dirs: &[".agents/skills/slopvac-prose"], files: &[], links: &[(SKILL, "/nonexistent-slopvac/SKILL.md")],
    args: &["init", "--no-skills", "--harness", "agents", "--harness", "opencode"],
    want: Want::Wrote(&[("AGENTS.md", Holds::Steered(None)), ("slopvac.toml", Holds::Config)]) })]
#[case::config_at_the_skill_dir_of_an_empty_project(Totality { dirs: &[], files: &[], links: &[],
    args: &["init", "--path", ".agents", "--no-skills", "--harness", "agents"],
    want: Want::Wrote(&[(".agents", Holds::Config), ("AGENTS.md", Holds::Steered(None))]) })]
#[case::kept_config_at_the_skill_dir(Totality { dirs: &[], files: &[(".agents", "schema_version = 3\n")], links: &[],
    args: &["init", "--path", ".agents", "--no-skills", "--harness", "agents"],
    want: Want::Wrote(&[("AGENTS.md", Holds::Steered(None))]) })]
#[case::codex_before_claude_linked_to_an_empty_override(Totality { dirs: &[], files: &[("AGENTS.override.md", "")], links: &[("CLAUDE.md", "AGENTS.override.md")],
    args: &["init", "--harness", "codex", "--harness", "claude"],
    want: Want::Wrote(&[("AGENTS.override.md", Holds::Steered(Some(""))), ("slopvac.toml", Holds::Config), (SKILL, Holds::Skill), (".claude/skills/slopvac-prose/SKILL.md", Holds::Skill)]) })]
fn the_init_plan_is_total_over_links_kept_files_and_case(#[case] layout: Totality) {
    let work = tempfile::tempdir().unwrap();
    let root = work.path();
    for dir in layout.dirs {
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    for (file, text) in layout.files {
        fs::write(root.join(file), text).unwrap();
    }
    for (link, to) in layout.links {
        // `{root}` in a target stands for the project path, for an absolute link into it.
        let to = to.replace("{root}", &root.display().to_string());
        std::os::unix::fs::symlink(to, root.join(link)).unwrap();
    }
    let before = tree(root);
    let out = slopvac(root).args(layout.args).output().expect("run");
    let stderr = String::from_utf8_lossy(&out.stderr);
    let written = match layout.want {
        Want::Refused(code, message) => {
            assert_eq!(out.status.code(), Some(2), "{stderr}");
            assert_eq!(String::from_utf8_lossy(&out.stdout), "");
            let head = format!("error[{code}]: {message}");
            assert!(stderr.starts_with(&head), "{stderr}\nwant: {head}");
            assert_eq!(tree(root), before);
            return;
        }
        Want::Wrote(written) => written,
    };
    assert_eq!(out.status.code(), Some(0), "{stderr}");
    let after = tree(root);
    let expected = |rel: &str| {
        let (_, holds) = written.iter().find(|(path, _)| *path == rel)?;
        Some(match holds {
            Holds::Config => reference(None, "slopvac.toml"),
            Holds::Skill => reference(None, SKILL),
            Holds::Steered(text) => reference(*text, "AGENTS.md"),
        })
    };
    for (rel, _) in written {
        let found = after.iter().find(|(path, _, _)| path == rel);
        assert_eq!(
            found.map(|(_, kind, bytes)| (*kind, bytes.clone())),
            Some(("file", expected(rel).unwrap_or_default())),
            "{rel}"
        );
    }
    for entry in &before {
        if expected(&entry.0).is_none() {
            assert!(after.contains(entry), "{} changed", entry.0);
        }
    }
    for (path, kind, _) in &after {
        let known = before.iter().any(|(p, _, _)| p == path)
            || written.iter().any(|(rel, _)| rel == path)
            || (*kind == "dir"
                && written
                    .iter()
                    .any(|(rel, _)| rel.starts_with(&format!("{path}/"))));
        assert!(known, "{path} ({kind}) is not expected");
    }
}
