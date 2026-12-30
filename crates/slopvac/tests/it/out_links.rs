//! The output-path link rule for `lint --out` and `init --path` (policies 1.8): below the
//! working directory a link in any directory of the path or at the file is refused; outside it
//! only a link at the file is refused. A refused write exits 2 with `output-failed` and leaves
//! the target unchanged.
#![cfg(unix)]
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Output;

use snapbox::cmd::{Command, cargo_bin};

/// A temp root with its links resolved (macOS `/var` is `/private/var`), holding `work/`
/// (the working directory) and `outside/`.
struct Fixture {
    _guard: tempfile::TempDir,
    work: PathBuf,
    outside: PathBuf,
}

fn fixture() -> Fixture {
    let guard = tempfile::tempdir().unwrap();
    let root = guard.path().canonicalize().unwrap();
    let work = root.join("work");
    let outside = root.join("outside");
    fs::create_dir(&work).unwrap();
    fs::create_dir(&outside).unwrap();
    fs::write(work.join("in.md"), "Hello.\n").unwrap();
    Fixture {
        _guard: guard,
        work,
        outside,
    }
}

fn slopvac(dir: &Path, args: &[&str]) -> Output {
    let mut cmd = Command::new(cargo_bin!("slopvac"));
    for var in [
        "SLOPVAC_OFFLINE",
        "SLOPVAC_LOG",
        "FORCE_COLOR",
        "CLICOLOR_FORCE",
    ] {
        cmd = cmd.env_remove(var);
    }
    cmd.env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap()
}

fn lint_out(dir: &Path, out: &str) -> Output {
    slopvac(dir, &["lint", "in.md", "--out", out])
}

fn init_at(dir: &Path, path: &str, force: bool) -> Output {
    let mut args = vec!["init", "--skip-agents", "--path", path];
    if force {
        args.push("--force");
    }
    slopvac(dir, &args)
}

fn refused(out: &Output) {
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "stderr: {err}");
    assert!(err.contains("error[output-failed]:"), "stderr: {err}");
}

fn wrote(out: &Output) {
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(matches!(out.status.code(), Some(0 | 1)), "stderr: {err}");
}

/// Both commands, so each case runs once per writer.
type Writer = fn(&Path, &str, bool) -> Output;

fn lint_writer(dir: &Path, path: &str, _force: bool) -> Output {
    lint_out(dir, path)
}

const WRITERS: [(&str, Writer); 2] = [("lint", lint_writer), ("init", init_at)];

#[test]
fn a_directory_link_under_the_working_directory_is_refused() {
    for (name, write) in WRITERS {
        let fx = fixture();
        fs::create_dir(fx.work.join("real")).unwrap();
        symlink(fx.work.join("real"), fx.work.join("link")).unwrap();
        refused(&write(&fx.work, "link/r.txt", false));
        assert!(!fx.work.join("real/r.txt").exists(), "{name}");
    }
}

#[test]
fn a_file_link_under_the_working_directory_is_refused() {
    for (name, write) in WRITERS {
        for force in [false, true] {
            let fx = fixture();
            fs::write(fx.work.join("target.txt"), "keep\n").unwrap();
            symlink(fx.work.join("target.txt"), fx.work.join("out.txt")).unwrap();
            refused(&write(&fx.work, "out.txt", force));
            assert_eq!(
                fs::read_to_string(fx.work.join("target.txt")).unwrap(),
                "keep\n",
                "{name} force={force}"
            );
            assert!(
                fs::symlink_metadata(fx.work.join("out.txt"))
                    .unwrap()
                    .is_symlink(),
                "{name} force={force}"
            );
        }
    }
}

#[test]
fn a_directory_link_outside_the_working_directory_is_followed() {
    for (name, write) in WRITERS {
        let fx = fixture();
        fs::create_dir(fx.outside.join("real")).unwrap();
        symlink(fx.outside.join("real"), fx.outside.join("link")).unwrap();
        let path = fx.outside.join("link/r.txt");
        wrote(&write(&fx.work, path.to_str().unwrap(), false));
        assert!(fx.outside.join("real/r.txt").is_file(), "{name}");
    }
}

#[test]
fn a_file_link_outside_the_working_directory_is_refused() {
    for (name, write) in WRITERS {
        let fx = fixture();
        fs::write(fx.outside.join("target.txt"), "keep\n").unwrap();
        symlink(fx.outside.join("target.txt"), fx.outside.join("out.txt")).unwrap();
        let path = fx.outside.join("out.txt");
        refused(&write(&fx.work, path.to_str().unwrap(), false));
        assert_eq!(
            fs::read_to_string(fx.outside.join("target.txt")).unwrap(),
            "keep\n",
            "{name}"
        );
    }
}

#[test]
fn a_new_report_is_owner_only() {
    let fx = fixture();
    wrote(&lint_out(&fx.work, "r.txt"));
    let mode = fs::metadata(fx.work.join("r.txt"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn a_report_replacing_a_file_is_owner_only() {
    let fx = fixture();
    let out = fx.work.join("r.txt");
    fs::write(&out, "old\n").unwrap();
    fs::set_permissions(&out, fs::Permissions::from_mode(0o644)).unwrap();
    wrote(&lint_out(&fx.work, "r.txt"));
    let mode = fs::metadata(&out).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
}

#[test]
fn a_leaf_link_to_a_directory_is_an_output_failure_for_init() {
    let fx = fixture();
    fs::create_dir(fx.work.join("real")).unwrap();
    symlink(fx.work.join("real"), fx.work.join("link")).unwrap();
    refused(&init_at(&fx.work, "link", false));
    assert!(
        fs::symlink_metadata(fx.work.join("link"))
            .unwrap()
            .is_symlink()
    );
}

#[test]
fn a_dotdot_after_a_dangling_link_never_lands_on_an_input() {
    let fx = fixture();
    let other = fx.work.parent().unwrap().join("other");
    fs::create_dir(&other).unwrap();
    fs::write(other.join("a.md"), "Hello.\n").unwrap();
    symlink("../other/absent", fx.outside.join("link")).unwrap();
    let out = slopvac(
        &fx.work,
        &["lint", "../other/a.md", "--out", "../outside/link/../a.md"],
    );
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert_eq!(fs::read_to_string(other.join("a.md")).unwrap(), "Hello.\n");
}

#[test]
fn heavy_a_directory_spelling_never_replaces_a_file() {
    for (name, writer) in WRITERS {
        for spelling in ["notes.txt/", "notes.txt/."] {
            let fx = fixture();
            fs::write(fx.work.join("notes.txt"), "keep\n").unwrap();
            refused(&writer(&fx.work, spelling, true));
            assert_eq!(
                fs::read_to_string(fx.work.join("notes.txt")).unwrap(),
                "keep\n",
                "{name} {spelling}"
            );
        }
    }
}

#[test]
fn heavy_a_directory_spelling_of_a_file_reports_not_a_directory() {
    for (name, writer) in WRITERS {
        let fx = fixture();
        fs::write(fx.work.join("notes.txt"), "keep\n").unwrap();
        let out = writer(&fx.work, "notes.txt/", true);
        refused(&out);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("not a directory"), "{name}: {err}");
        let out = writer(&fx.work, "made/new/", true);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("is a directory"), "{name}: {err}");
    }
}

#[test]
fn a_missing_name_spelled_as_a_directory_creates_nothing() {
    for (name, writer) in WRITERS {
        let fx = fixture();
        refused(&writer(&fx.work, "made/new/", true));
        assert!(!fx.work.join("made").exists(), "{name}");
    }
}

#[test]
fn init_on_a_real_directory_with_a_trailing_separator_is_a_usage_error() {
    let fx = fixture();
    fs::create_dir(fx.work.join("dir")).unwrap();
    let out = init_at(&fx.work, "dir/", true);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "stderr: {err}");
    assert!(err.contains("error[usage]:"), "stderr: {err}");
}

#[test]
fn a_dangling_directory_link_outside_names_the_same_new_file_either_way() {
    let fx = fixture();
    symlink("absent", fx.outside.join("link")).unwrap();
    wrote(&lint_out(&fx.work, "../outside/link/r.txt"));
    assert!(fx.outside.join("absent/r.txt").is_file());
}

/// On a case-insensitive file system, an absolute path that spells the working directory in
/// another case is still below it, so a link in it is refused. A case-sensitive volume skips.
#[test]
fn a_link_under_the_working_directory_is_refused_when_spelled_in_another_case() {
    for (name, write) in WRITERS {
        let fx = fixture();
        let upper = fx.work.parent().unwrap().join("WORK");
        if !upper.exists() {
            eprintln!("skipped: case-sensitive file system");
            return;
        }
        fs::create_dir(fx.work.join("real")).unwrap();
        symlink(fx.work.join("real"), fx.work.join("link")).unwrap();
        let spelled = upper.join("link/r.txt");
        refused(&write(&fx.work, spelled.to_str().unwrap(), false));
        assert!(!fx.work.join("real/r.txt").exists(), "{name}");
    }
}
