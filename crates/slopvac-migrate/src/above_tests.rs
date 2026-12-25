//! A config above the root that is swapped for a link between the walk's check and the read.
//!
//! No test can schedule a concurrent swap between the walk's `stat` and its open without a
//! hook in the release binary. These tests instead hand [`read`] a path on which the link is
//! already in place, which is the state the open meets after such a swap. They prove that the
//! open refuses the link and reads nothing through it. They cannot prove that no other read
//! of the walk follows a link, nor that a swap of the repository root itself is caught: the
//! handle on it is opened through the ambient path.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use slopvac_fs::fork_fence::FencedCommand as _;

use super::read;
use crate::Error;
use crate::config::Bounds;
use crate::limits::{Budget, Limits};
use crate::messages::config_symlink;

const OUTSIDE: &str = "schema_version = 3\nexclude = [\"**\"]\n";

/// A repository `<t>/repo` and a config outside it at `<t>/outside/x/slopvac.toml`.
fn layout(t: &Path) -> (PathBuf, PathBuf) {
    let t = fs::canonicalize(t).unwrap();
    let repo = t.join("repo");
    fs::create_dir_all(repo.join(".git")).unwrap();
    fs::create_dir_all(repo.join("pkg")).unwrap();
    fs::create_dir_all(t.join("outside/x")).unwrap();
    fs::write(t.join("outside/x/slopvac.toml"), OUTSIDE).unwrap();
    (repo, t.join("outside/x"))
}

/// The symlink refusal for `file`, as the walk names it, and that nothing was charged.
fn assert_refused_unread(file: &Path, bounds: &Bounds) {
    let mut budget = Budget::new(Limits::default());
    let got = read(file, bounds, &mut budget);
    let shown = slopvac_fs::display_under_root(file, &bounds.base);
    let Error::Lint(want) = config_symlink(&shown) else {
        unreachable!("the symlink refusal is a lint failure")
    };
    assert!(
        matches!(&got, Err(Error::Lint(message)) if *message == want),
        "{got:?}"
    );
    assert_eq!(budget.bytes(), 0, "nothing was read through the link");
}

/// A directory on the way to the config, swapped for a link to a directory outside the
/// repository, is refused before the config is opened.
#[test]
fn a_directory_on_the_way_that_is_a_link_is_refused_unread() {
    let t = tempfile::tempdir().unwrap();
    let (repo, outside) = layout(t.path());
    symlink(&outside, repo.join("link")).unwrap();
    let bounds = Bounds::of(repo.join("pkg"));
    assert_refused_unread(&repo.join("link/slopvac.toml"), &bounds);
}

/// The config itself, swapped for a link to a file outside the repository, is refused.
#[test]
fn a_config_that_is_a_link_is_refused_unread() {
    let t = tempfile::tempdir().unwrap();
    let (repo, outside) = layout(t.path());
    symlink(outside.join("slopvac.toml"), repo.join("slopvac.toml")).unwrap();
    let bounds = Bounds::of(repo.join("pkg"));
    assert_refused_unread(&repo.join("slopvac.toml"), &bounds);
}

/// A regular config in the repository is read and charged.
#[test]
fn a_regular_config_in_the_repository_is_read() {
    let t = tempfile::tempdir().unwrap();
    let (repo, _) = layout(t.path());
    fs::write(repo.join("slopvac.toml"), OUTSIDE).unwrap();
    let bounds = Bounds::of(repo.join("pkg"));
    let mut budget = Budget::new(Limits::default());
    let got = read(&repo.join("slopvac.toml"), &bounds, &mut budget);
    assert!(matches!(&got, Ok(Ok(text)) if text == OUTSIDE), "{got:?}");
    assert_eq!(budget.bytes(), OUTSIDE.len() as u64);
}

/// A config above the root that is a FIFO by the time it is read is refused as not a
/// regular file, under the registry's `migrate-unsafe-path`, instead of a read that blocks
/// until a writer opens the pipe.
///
/// The test calls the private [`read`] because the swap must land between the search
/// that saw a regular file and the read, a window that a run of the CLI cannot time.
#[test]
fn a_config_above_swapped_for_a_fifo_is_refused_not_read() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("project");
    std::fs::create_dir(&base).unwrap();
    let config = dir.path().join("slopvac.toml");
    let made = std::process::Command::new("mkfifo")
        .arg(&config)
        .status_fenced()
        .unwrap();
    assert!(made.success());
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut budget = Budget::new(Limits::default());
        let _ = tx.send(read(&config, &Bounds::of(base), &mut budget));
    });
    let result = rx
        .recv_timeout(Duration::from_secs(20))
        .expect("the read must not hang on a FIFO");
    let error = result.expect_err("the FIFO stops the run");
    assert_eq!(error.code(), "migrate-unsafe-path");
    assert!(
        error.to_string().contains("is not a regular file"),
        "{error}"
    );
}

/// A config above the root that is a symlink by the time it is read is not followed. It stops
/// the comparison with the symlink refusal that `docs/contract/config.md`, section 5, names:
/// `migrate-lint-failed`, with a message that names the link. Like the FIFO case, the swap
/// lands between the search and the read, so the test calls [`read`] directly.
#[test]
fn a_config_above_swapped_for_a_symlink_is_refused_as_a_config_symlink() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("project");
    std::fs::create_dir(&base).unwrap();
    let target = dir.path().join("real.toml");
    std::fs::write(&target, "schema_version = 3\n").unwrap();
    let config = dir.path().join("slopvac.toml");
    std::os::unix::fs::symlink(&target, &config).unwrap();
    let mut budget = Budget::new(Limits::default());

    let error = read(&config, &Bounds::of(base), &mut budget).expect_err("the link stops the run");

    assert_eq!(error.code(), "migrate-lint-failed");
    assert_eq!(
        error.to_string(),
        crate::messages::config_symlink("<external>/slopvac.toml").to_string()
    );
}
