//! A refused config file, and an `extends` target that a config cannot read, show the label
//! that every other config failure shows (policies.md, section 1.7; config.md, section 1.4.1):
//! relative to the working directory, with `..` for a file above it in the repository that holds
//! it, else `<external>/<file name>` when the file the read reaches is outside the working
//! directory, also when the name goes through `link/..`.
#![cfg(unix)]
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::Output;

use snapbox::cmd::{Command, cargo_bin};

fn slopvac(dir: &Path, args: &[&str]) -> Output {
    Command::new(cargo_bin!("slopvac"))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap()
}

/// `work/link` points at `outside/dir`, so `link/..` is `outside`, where `x.toml` has an
/// unknown key on line 2. A `x.toml` also sits in `work`, as a lexical fold would find it.
fn fixture() -> (tempfile::TempDir, std::path::PathBuf) {
    let guard = tempfile::tempdir().unwrap();
    let root = guard.path().canonicalize().unwrap();
    let work = root.join("work");
    fs::create_dir_all(root.join("outside/dir")).unwrap();
    fs::create_dir(&work).unwrap();
    fs::write(work.join("in.md"), "Hello.\n").unwrap();
    let bad = "schema_version = 3\nbogus = 1\n";
    fs::write(root.join("outside/x.toml"), bad).unwrap();
    fs::write(work.join("x.toml"), bad).unwrap();
    symlink(root.join("outside/dir"), work.join("link")).unwrap();
    (guard, work)
}

fn first_location(err: &str) -> &str {
    err.lines().find(|l| l.starts_with(" --> ")).unwrap_or("")
}

#[test]
fn a_rejected_config_behind_link_dotdot_shows_its_physical_label() {
    let (_guard, work) = fixture();
    let out = slopvac(&work, &["lint", "--config", "link/../x.toml", "in.md"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "stderr: {err}");
    assert!(err.contains("error[config-unknown-key]:"), "stderr: {err}");
    assert_eq!(first_location(&err), " --> <external>/x.toml:2:1", "{err}");
}

#[test]
fn a_rejected_config_outside_the_working_directory_shows_the_external_label() {
    let (_guard, work) = fixture();
    let out = slopvac(&work, &["lint", "--config", "../outside/x.toml", "in.md"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(first_location(&err), " --> <external>/x.toml:2:1", "{err}");
}

#[test]
fn a_rejected_config_inside_the_working_directory_keeps_its_name() {
    let (_guard, work) = fixture();
    let out = slopvac(&work, &["lint", "--config", "x.toml", "in.md"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(first_location(&err), " --> x.toml:2:1", "{err}");
}

#[test]
fn a_rejected_config_below_the_working_directory_shows_its_project_relative_path() {
    let (_guard, work) = fixture();
    fs::create_dir(work.join("sub")).unwrap();
    fs::write(work.join("sub/x.toml"), "schema_version = 3\nbogus = 1\n").unwrap();
    let out = slopvac(&work, &["lint", "--config", "sub/x.toml", "in.md"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(first_location(&err), " --> sub/x.toml:2:1", "{err}");
}

/// The `path` of the one notice of a `lint --format json` run in `dir`, and its message.
fn notice(dir: &Path, args: &[&str]) -> (serde_json::Value, String) {
    let out = slopvac(dir, &[&["lint", "--format", "json"], args].concat());
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let notice = &report["notices"][0];
    let message = notice["message"].as_str().unwrap_or_default().to_owned();
    (notice["path"].clone(), message)
}

/// A refused `--config` file above the working directory, in the repository that holds it, is
/// inside the project: it shows relative to the working directory with `..`, in the pointer and
/// in the notice's `path` (config.md, section 1.4.1). Outside a repository it stays external.
#[rstest::rstest]
#[case::in_the_repository(true, "../outside/x.toml")]
#[case::no_repository(false, "<external>/x.toml")]
fn a_rejected_config_above_the_working_directory_shows_as_the_project_places_it(
    #[case] git: bool,
    #[case] want: &str,
) {
    let (_guard, work) = fixture();
    if git {
        fs::create_dir(work.parent().unwrap().join(".git")).unwrap();
    }
    let (path, message) = notice(&work, &["--config", "../outside/x.toml", "in.md"]);
    assert_eq!(path, serde_json::json!(want), "{message}");
    assert!(message.contains(&format!(" --> {want}:2:1")), "{message}");
}

/// `pkg/slopvac.toml` extends `extends`, which does not exist. The error names the file it
/// could not read as the project places it: relative to the working directory, with `..` when it
/// climbs out of it inside the repository, also below a directory that is missing;
/// `<external>/<file name>` above the working directory when no repository holds it. A missing
/// file behind `away`, a link out of the repository, or behind `dangling`, a link to nothing,
/// cannot be placed inside and stays external. So does one that `..` reaches through `away`,
/// which opens beside the link's target, or through `missing`, which cannot be opened at all.
#[rstest::rstest]
#[case::from_the_repository_root(true, "", "../nope.toml", "`nope.toml`", "pkg/slopvac.toml")]
#[case::from_the_config_directory(true, "pkg", "../nope.toml", "`../nope.toml`", "slopvac.toml")]
#[case::below_a_missing_directory(
    true,
    "pkg",
    "../shared/base.toml",
    "`../shared/base.toml`",
    "slopvac.toml"
)]
#[case::no_repository(false, "pkg", "../nope.toml", "`<external>/nope.toml`", "slopvac.toml")]
#[case::no_repository_below_a_missing_directory(
    false,
    "pkg",
    "../shared/base.toml",
    "`<external>/base.toml`",
    "slopvac.toml"
)]
#[case::through_a_link_out_of_the_repository(
    true,
    "pkg",
    "../away/shared/base.toml",
    "`<external>/base.toml`",
    "slopvac.toml"
)]
#[case::through_a_dangling_link(
    true,
    "pkg",
    "../dangling/base.toml",
    "`<external>/base.toml`",
    "slopvac.toml"
)]
#[case::through_a_link_then_dotdot(
    true,
    "pkg",
    "../away/../shared/base.toml",
    "`<external>/base.toml`",
    "slopvac.toml"
)]
#[case::through_a_missing_directory_then_dotdot(
    true,
    "pkg",
    "../missing/../shared/base.toml",
    "`<external>/base.toml`",
    "slopvac.toml"
)]
fn a_missing_extends_target_shows_as_the_project_places_it(
    #[case] git: bool,
    #[case] cwd: &str,
    #[case] extends: &str,
    #[case] target: &str,
    #[case] file: &str,
) {
    let guard = tempfile::tempdir().unwrap();
    let away = tempfile::tempdir().unwrap();
    let root = guard.path().canonicalize().unwrap();
    if git {
        fs::create_dir(root.join(".git")).unwrap();
    }
    fs::create_dir(root.join("pkg")).unwrap();
    fs::create_dir(away.path().join("nested")).unwrap();
    symlink(away.path().join("nested"), root.join("away")).unwrap();
    symlink(root.join("nothing"), root.join("dangling")).unwrap();
    fs::write(
        root.join("pkg/slopvac.toml"),
        format!("schema_version = 3\nextends = [\"{extends}\"]\n"),
    )
    .unwrap();
    fs::write(root.join("pkg/a.md"), "Hello.\n").unwrap();
    let dir = root.join(cwd);
    let input = if cwd.is_empty() { "pkg/a.md" } else { "a.md" };
    let (path, message) = notice(&dir, &[input]);
    assert_eq!(path, serde_json::json!(file), "{message}");
    assert!(
        message.starts_with(&format!("cannot read the extended config {target}: ")),
        "{message}"
    );

    let out = slopvac(
        &dir,
        &["lint", "--explain-config", "--format", "json", input],
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{err}");
    assert!(
        err.starts_with(&format!(
            "error[config-extends-missing]: cannot read the extended config {target}: "
        )),
        "{err}"
    );
}
