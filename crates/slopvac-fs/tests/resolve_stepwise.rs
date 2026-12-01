//! `resolve_stepwise` resolves a path one component at a time, as the kernel opens it.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use slopvac_fs::resolve_stepwise;

fn tree() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    std::fs::create_dir_all(base.join("work/sub")).unwrap();
    std::fs::create_dir_all(base.join("elsewhere/dir")).unwrap();
    std::fs::write(base.join("work/file"), "").unwrap();
    symlink(base.join("elsewhere/dir"), base.join("work/link")).unwrap();
    symlink("elsewhere/dir", base.join("rel")).unwrap();
    (dir, base)
}

#[test]
fn dot_dot_after_a_link_leaves_the_link_target() {
    let (_t, base) = tree();
    let work = base.join("work");
    let got = resolve_stepwise(&work, Path::new("link/../rules.md")).unwrap();
    assert_eq!(got.path, base.join("elsewhere/rules.md"));
    assert_eq!(got.links, vec![work]);
}

#[test]
fn a_relative_link_target_applies_in_the_link_directory() {
    let (_t, base) = tree();
    let got = resolve_stepwise(&base.join("work"), &base.join("rel/x.md")).unwrap();
    assert_eq!(got.path, base.join("elsewhere/dir/x.md"));
    assert_eq!(got.links, vec![base]);
}

#[test]
fn plain_directories_dot_and_a_missing_tail_resolve_by_name() {
    let (_t, base) = tree();
    let work = base.join("work");
    let got = resolve_stepwise(&work, Path::new("./sub/../new/deep/../f.md")).unwrap();
    assert_eq!(got.path, work.join("new/f.md"));
    assert_eq!(got.links, Vec::<PathBuf>::new());
    assert!(got.through_missing);
}

#[test]
fn a_path_of_existing_directories_is_not_through_a_missing_one() {
    let (_t, base) = tree();
    let work = base.join("work");
    let got = resolve_stepwise(&work, Path::new("sub/../link/f.md")).unwrap();
    assert_eq!(got.path, base.join("elsewhere/dir/f.md"));
    assert!(!got.through_missing);
}

#[test]
fn dot_dot_out_of_a_missing_directory_resolves_links_again() {
    let (_t, base) = tree();
    let work = base.join("work");
    let got = resolve_stepwise(&work, Path::new("new/../link/f.md")).unwrap();
    assert_eq!(got.path, base.join("elsewhere/dir/f.md"));
    assert_eq!(got.links, vec![work]);
    assert!(got.through_missing);
}

#[test]
fn the_last_component_is_not_followed() {
    let (_t, base) = tree();
    let work = base.join("work");
    let got = resolve_stepwise(&work, Path::new("link")).unwrap();
    assert_eq!(got.path, work.join("link"));
    assert_eq!(got.links, Vec::<PathBuf>::new());
}

#[test]
fn a_file_before_the_last_component_is_not_a_directory() {
    let (_t, base) = tree();
    let err = resolve_stepwise(&base.join("work"), Path::new("file/../x")).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::NotADirectory);
}

#[test]
fn a_link_loop_stops_with_eloop() {
    let (_t, base) = tree();
    symlink("loop", base.join("loop")).unwrap();
    let err = resolve_stepwise(&base, Path::new("loop/x")).unwrap_err();
    assert_eq!(
        err.raw_os_error(),
        Some(rustix::io::Errno::LOOP.raw_os_error())
    );
}
