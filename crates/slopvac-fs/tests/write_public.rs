//! Atomic writes through the public API: visibility, cleanup and path-free errors.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use std::fmt::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use cap_std::ambient_authority;
use cap_std::fs::Dir;
use slopvac_fs::{Error, Reason, WriteOptions, write_atomic};

fn root(dir: &tempfile::TempDir) -> Dir {
    Dir::open_ambient_dir(dir.path(), ambient_authority()).unwrap()
}

fn chain(err: &Error) -> String {
    let mut text = format!("{err} | {err:?}");
    let mut src = std::error::Error::source(err);
    while let Some(e) = src {
        write!(text, " | {e} | {e:?}").unwrap();
        src = e.source();
    }
    text
}

#[test]
fn nightly_a_concurrent_reader_sees_the_old_or_the_new_content_never_a_mix() {
    const LEN: usize = 256 * 1024;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("f"), vec![b'a'; LEN]).unwrap();
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let r = root(&dir);
            for i in 0..100 {
                let byte = if i % 2 == 0 { b'b' } else { b'a' };
                write_atomic(&r, Path::new("f"), &vec![byte; LEN], WriteOptions::new()).unwrap();
            }
            done.store(true, Ordering::Release);
        });
        let mut reads = 0_u32;
        while !done.load(Ordering::Acquire) || reads == 0 {
            let seen = std::fs::read(dir.path().join("f")).unwrap();
            assert_eq!(seen.len(), LEN, "a reader saw a short file");
            assert!(
                seen.iter().all(|b| *b == seen[0]),
                "a reader saw a mix of old and new content"
            );
            reads += 1;
        }
    });
}

#[test]
fn builder_options_apply() {
    let dir = tempfile::tempdir().unwrap();
    let opts = WriteOptions::new()
        .create_parents(true)
        .new_file_mode(0o644);
    write_atomic(&root(&dir), Path::new("a/b/f"), b"x", opts).unwrap();
    let mode = std::fs::metadata(dir.path().join("a/b/f"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o644);
}

#[test]
fn a_forced_mode_replaces_the_wider_mode_of_an_existing_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("f");
    std::fs::write(&path, b"old").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    let opts = WriteOptions::new().forced_mode(0o600);
    write_atomic(&root(&dir), Path::new("f"), b"new", opts).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"new");
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn write_errors_keep_the_path_out_of_their_text_and_reach_it_through_path() {
    let dir = tempfile::tempdir().unwrap();
    let rel = Path::new("secret-name/f");
    let err = write_atomic(&root(&dir), rel, b"x", WriteOptions::new()).unwrap_err();
    assert!(matches!(err, Error::Io { .. }), "{err:?}");
    assert_eq!(err.path(), Some(rel));
    let text = chain(&err);
    assert!(!text.contains("secret-name"), "{text}");
    assert!(
        !text.contains(&dir.path().to_string_lossy().into_owned()),
        "{text}"
    );
}

#[test]
fn refused_targets_keep_the_path_out_of_their_text() {
    let dir = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink("elsewhere", dir.path().join("secret-link")).unwrap();
    let r = root(&dir);
    for (rel, want) in [
        ("secret-link", Reason::DestinationSymlink),
        ("../secret-up", Reason::NotRelative),
    ] {
        let err = write_atomic(&r, Path::new(rel), b"x", WriteOptions::new()).unwrap_err();
        assert!(
            matches!(&err, Error::UnsafeTarget { reason, .. } if *reason == want),
            "{rel}: {err:?}"
        );
        assert!(!chain(&err).contains("secret"), "{}", chain(&err));
    }
}

#[test]
fn a_file_whose_mode_has_no_read_bit_is_replaced_and_leaves_no_temporary_file() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("f");
    std::fs::write(&target, b"old").unwrap();
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o200)).unwrap();

    let result = write_atomic(&root(&dir), Path::new("f"), b"new", WriteOptions::new());

    let names: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    let mode = std::fs::symlink_metadata(&target)
        .unwrap()
        .permissions()
        .mode()
        & 0o7777;
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600)).unwrap();
    result.unwrap();
    assert_eq!(names, ["f"], "no temporary file is left");
    assert_eq!(mode, 0o200, "the mode is kept");
    assert_eq!(std::fs::read(&target).unwrap(), b"new");
}

#[test]
fn write_atomic_with_replaces_a_file_whose_mode_has_no_read_bit_and_leaves_no_temporary_file() {
    if rustix::process::geteuid().is_root() {
        // File permissions do not apply to root, so a reopen by name would not fail.
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("f");
    std::fs::write(&target, b"old").unwrap();
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o200)).unwrap();

    let result = slopvac_fs::write_atomic_with(
        &root(&dir),
        Path::new("f"),
        b"new",
        WriteOptions::new(),
        |_| Ok(true),
        |_, _| Ok(true),
    );

    let names: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    let mode = std::fs::symlink_metadata(&target)
        .unwrap()
        .permissions()
        .mode()
        & 0o7777;
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600)).unwrap();
    result.unwrap();
    assert_eq!(names, ["f"], "no temporary file is left");
    assert_eq!(mode, 0o200, "the mode is kept");
    assert_eq!(std::fs::read(&target).unwrap(), b"new");
}

/// Remove the temporary file of the write to `f` in `dir`.
fn remove_staged(dir: &Path) -> std::io::Result<bool> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with(".f.slopvac-"))
        {
            std::fs::remove_file(path)?;
        }
    }
    Ok(true)
}

#[test]
fn a_staged_file_removed_by_the_guard_fails_the_replace_for_write_atomic_if_and_is_a_change_for_write_atomic_with()
 {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("f"), b"old").unwrap();

    let guarded = slopvac_fs::write_atomic_if(
        &root(&dir),
        Path::new("f"),
        b"new",
        WriteOptions::new(),
        |_, _| remove_staged(dir.path()),
    );
    let with = slopvac_fs::write_atomic_with(
        &root(&dir),
        Path::new("f"),
        b"new",
        WriteOptions::new(),
        |_| Ok(true),
        |_, _| remove_staged(dir.path()),
    );

    let Err(Error::Io { op, source, .. }) = guarded else {
        panic!("expected Error::Io, got {guarded:?}");
    };
    assert_eq!(op, slopvac_fs::Op::Replace);
    assert_eq!(source.raw_os_error(), Some(2), "ENOENT");
    assert!(matches!(with, Err(Error::StagedChanged { .. })), "{with:?}");
    assert_eq!(std::fs::read(dir.path().join("f")).unwrap(), b"old");
}
