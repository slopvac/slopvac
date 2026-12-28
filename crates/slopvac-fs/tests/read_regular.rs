//! Confined and plain reads of regular files, through the public API.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use slopvac_fs::fork_fence::FencedCommand as _;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;

use cap_std::ambient_authority;
use cap_std::fs::Dir;
use rstest::rstest;
use slopvac_fs::{
    InputKind, MAX_DOCUMENT_BYTES, ReadOptions, read_capped_regular, read_capped_regular_in,
    read_capped_regular_in_with, read_capped_regular_nofollow_to_string,
    read_capped_regular_to_string, read_capped_regular_to_string_in, read_regular_prefix,
};

fn root(dir: &tempfile::TempDir) -> Dir {
    Dir::open_ambient_dir(dir.path(), ambient_authority()).unwrap()
}

/// Restores owner access to a directory on drop, so the temp directory that
/// holds it can be deleted even when the test panics.
struct Unlock<'a>(&'a Path);

impl Drop for Unlock<'_> {
    fn drop(&mut self) {
        let _ = std::fs::set_permissions(self.0, std::fs::Permissions::from_mode(0o700));
    }
}

/// A tree with a plain file, a nested file, links, a FIFO and a directory.
fn tree() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    std::fs::write(p.join("a.txt"), b"hello").unwrap();
    std::fs::create_dir_all(p.join("d/e")).unwrap();
    std::fs::write(p.join("d/e/f.txt"), b"nested").unwrap();
    std::fs::write(p.join("big"), [b'x'; 11]).unwrap();
    std::fs::write(p.join("bad-utf8"), [0xff, 0xfe]).unwrap();
    symlink("a.txt", p.join("link")).unwrap();
    symlink("d", p.join("dlink")).unwrap();
    std::fs::hard_link(p.join("a.txt"), p.join("hard")).unwrap();
    let made = std::process::Command::new("mkfifo")
        .arg(p.join("fifo"))
        .status_fenced()
        .unwrap();
    assert!(made.success());
    drop(std::os::unix::net::UnixListener::bind(p.join("sock")).unwrap());
    dir
}

#[rstest]
#[case::plain("a.txt", b"hello")]
#[case::dot_prefix("./a.txt", b"hello")]
#[case::nested("d/e/f.txt", b"nested")]
fn confined_read_returns_the_content(#[case] rel: &str, #[case] want: &[u8]) {
    let t = tree();
    // `a.txt` has a second link, so use a copy for the hard-link-free cases.
    std::fs::remove_file(t.path().join("hard")).unwrap();
    assert_eq!(
        read_capped_regular_in(&root(&t), Path::new(rel), 100).unwrap(),
        want
    );
}

#[rstest]
#[case::missing_file("missing", InputKind::NotFound)]
#[case::missing_ancestor("nope/f", InputKind::NotFound)]
#[case::file_as_ancestor("a.txt/f", InputKind::NotFound)]
#[case::final_symlink("link", InputKind::Symlink)]
#[case::ancestor_symlink("dlink/e/f.txt", InputKind::Symlink)]
#[case::directory("d", InputKind::NotRegular)]
#[case::fifo("fifo", InputKind::NotRegular)]
#[case::socket("sock", InputKind::NotRegular)]
#[case::too_large("big", InputKind::TooLarge)]
#[case::hard_linked("hard", InputKind::MultiplyLinked)]
fn confined_read_refuses_with_a_matchable_kind(#[case] rel: &str, #[case] kind: InputKind) {
    let t = tree();
    let err = read_capped_regular_in(&root(&t), Path::new(rel), 10).unwrap_err();
    assert_eq!(err.input_kind(), Some(kind), "{err:?}");
    assert_eq!(err.path(), Some(Path::new(rel)));
}

#[rstest]
#[case::parent("../a.txt")]
#[case::inner_parent("d/../a.txt")]
#[case::absolute("/etc/passwd")]
#[case::empty("")]
fn confined_read_rejects_paths_that_leave_the_root(#[case] rel: &str) {
    let t = tree();
    let err = read_capped_regular_in(&root(&t), Path::new(rel), 100).unwrap_err();
    assert_eq!(err.input_kind(), Some(InputKind::UnsafePath), "{err:?}");
    assert_eq!(err.path(), Some(Path::new(rel)));
}

#[test]
fn a_real_failing_open_is_an_io_error_with_its_os_code_and_no_path_in_the_text() {
    if rustix::process::geteuid().is_root() {
        // Permissions do not apply to root.
        return;
    }
    let t = tree();
    let path = t.path().join("a.txt");
    std::fs::remove_file(t.path().join("hard")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
    let err = read_capped_regular(&path, 100, ReadOptions::new()).unwrap_err();
    assert_eq!(err.input_kind(), Some(InputKind::Io), "{err:?}");
    assert_eq!(err.path(), Some(path.as_path()));
    let source = std::error::Error::source(&err).expect("the I/O error is the source");
    let source = source.downcast_ref::<std::io::Error>().unwrap();
    assert_eq!(source.raw_os_error(), Some(13), "EACCES");
    assert_eq!(source.kind(), std::io::ErrorKind::PermissionDenied);
    let secret = t.path().to_string_lossy().into_owned();
    let text = format!("{err} | {err:?} | {source} | {source:?}");
    assert!(!text.contains(&secret) && !text.contains("a.txt"), "{text}");
}

#[test]
fn a_file_of_exactly_the_cap_is_accepted() {
    let t = tree();
    assert_eq!(
        read_capped_regular_in(&root(&t), Path::new("big"), 11)
            .unwrap()
            .len(),
        11
    );
}

/// A sparse file of `len` bytes reads as that many NUL bytes, which are valid UTF-8.
fn sparse_file(dir: &tempfile::TempDir, len: u64) -> std::path::PathBuf {
    let path = dir.path().join("sparse");
    std::fs::File::create(&path).unwrap().set_len(len).unwrap();
    path
}

#[test]
fn a_document_of_exactly_the_document_cap_is_read_whole() {
    let t = tree();
    let path = sparse_file(&t, MAX_DOCUMENT_BYTES);
    let text =
        read_capped_regular_to_string(&path, MAX_DOCUMENT_BYTES, ReadOptions::new()).unwrap();
    assert_eq!(text.len() as u64, MAX_DOCUMENT_BYTES);
}

#[test]
fn a_document_one_byte_over_the_document_cap_is_refused() {
    let t = tree();
    let path = sparse_file(&t, MAX_DOCUMENT_BYTES + 1);
    let err =
        read_capped_regular_to_string(&path, MAX_DOCUMENT_BYTES, ReadOptions::new()).unwrap_err();
    assert_eq!(err.input_kind(), Some(InputKind::TooLarge), "{err:?}");
}

/// A file whose size is over the cap is refused from its metadata, before any byte is read.
#[test]
fn a_refusal_from_the_size_reads_no_byte() {
    let t = tree();
    let path = sparse_file(&t, 101);
    let err = read_capped_regular(&path, 100, ReadOptions::new()).unwrap_err();
    assert_eq!(
        (err.input_kind(), err.oversize_bytes_read()),
        (Some(InputKind::TooLarge), Some(0)),
        "{err:?}"
    );
    let r = root(&t);
    let err = read_capped_regular_in(&r, Path::new("sparse"), 100).unwrap_err();
    assert_eq!(err.oversize_bytes_read(), Some(0), "{err:?}");
}

/// A regular file that reports no size but holds more than the cap, as a `/proc` file does, is
/// read up to the cap and one byte more before the refusal.
#[cfg(target_os = "linux")]
#[test]
fn a_refusal_while_reading_counts_the_cap_and_one_byte() {
    let path = Path::new("/proc/self/status");
    assert_eq!(std::fs::metadata(path).unwrap().len(), 0);
    let err = read_capped_regular(path, 8, ReadOptions::new()).unwrap_err();
    assert_eq!(
        (err.input_kind(), err.oversize_bytes_read()),
        (Some(InputKind::TooLarge), Some(9)),
        "{err:?}"
    );
}

/// Only a refusal for size carries a count of the bytes read.
#[test]
fn only_a_refusal_for_size_counts_bytes_read() {
    let t = tree();
    let err = read_capped_regular(&t.path().join("missing"), 100, ReadOptions::new()).unwrap_err();
    assert_eq!(
        (err.input_kind(), err.oversize_bytes_read()),
        (Some(InputKind::NotFound), None)
    );
}

#[test]
fn to_string_reports_invalid_utf8_and_passes_valid_text() {
    let t = tree();
    let r = root(&t);
    assert_eq!(
        read_capped_regular_to_string_in(&r, Path::new("d/e/f.txt"), 100).unwrap(),
        "nested"
    );
    let err = read_capped_regular_to_string_in(&r, Path::new("bad-utf8"), 100).unwrap_err();
    assert_eq!(err.input_kind(), Some(InputKind::NotUtf8));
    let err = read_capped_regular_to_string(&t.path().join("bad-utf8"), 100, ReadOptions::new())
        .unwrap_err();
    assert_eq!(err.input_kind(), Some(InputKind::NotUtf8));
}

#[test]
fn plain_reader_accepts_hard_links_unless_told_otherwise() {
    let t = tree();
    let hard = t.path().join("hard");
    assert_eq!(
        read_capped_regular(&hard, 100, ReadOptions::new()).unwrap(),
        b"hello"
    );
    let strict = ReadOptions::new().reject_multiply_linked(true);
    let err = read_capped_regular(&hard, 100, strict).unwrap_err();
    assert_eq!(err.input_kind(), Some(InputKind::MultiplyLinked));
}

#[test]
fn confined_reader_with_options_accepts_hard_links_unless_told_otherwise() {
    let t = tree();
    let r = root(&t);
    let hard = Path::new("hard");
    // No size limit: u64::MAX must not overflow the cap arithmetic.
    assert_eq!(
        read_capped_regular_in_with(&r, hard, u64::MAX, ReadOptions::new()).unwrap(),
        b"hello"
    );
    let strict = ReadOptions::new().reject_multiply_linked(true);
    let err = read_capped_regular_in_with(&r, hard, u64::MAX, strict).unwrap_err();
    assert_eq!(err.input_kind(), Some(InputKind::MultiplyLinked));
}

#[rstest]
#[case::missing("missing", InputKind::NotFound)]
#[case::missing_dir("nope/f", InputKind::NotFound)]
#[case::final_symlink("link", InputKind::Symlink)]
#[case::directory("d", InputKind::NotRegular)]
#[case::fifo("fifo", InputKind::NotRegular)]
#[case::socket("sock", InputKind::NotRegular)]
#[case::too_large("big", InputKind::TooLarge)]
fn plain_reader_refuses_with_a_matchable_kind(#[case] rel: &str, #[case] kind: InputKind) {
    let t = tree();
    let path = t.path().join(rel);
    let err = read_capped_regular(&path, 10, ReadOptions::new()).unwrap_err();
    assert_eq!(err.input_kind(), Some(kind), "{err:?}");
    assert_eq!(err.path(), Some(path.as_path()));
    let secret = t.path().to_string_lossy().into_owned();
    assert!(!format!("{err} {err:?}").contains(&secret));
}

#[test]
fn plain_reader_follows_symlinked_directories_above_the_file() {
    let t = tree();
    let path = t.path().join("dlink/e/f.txt");
    assert_eq!(
        read_capped_regular(&path, 100, ReadOptions::new()).unwrap(),
        b"nested"
    );
}

/// The no-follow reader reads the file at a resolved path, and refuses a link anywhere on it,
/// the last component included, instead of following it.
#[rstest]
#[case::plain("d/e/f.txt", Ok("nested"))]
#[case::final_symlink("link", Err(InputKind::Symlink))]
#[case::ancestor_symlink("dlink/e/f.txt", Err(InputKind::Symlink))]
#[case::parent_component("d/../a.txt", Err(InputKind::UnsafePath))]
#[case::missing("d/nope", Err(InputKind::NotFound))]
fn nofollow_reader_reads_only_the_file_at_the_path(
    #[case] rel: &str,
    #[case] want: std::result::Result<&str, InputKind>,
) {
    let t = tree();
    let path = std::fs::canonicalize(t.path()).unwrap().join(rel);
    let got = read_capped_regular_nofollow_to_string(&path, 100, ReadOptions::new());
    match want {
        Ok(text) => assert_eq!(got.unwrap(), text),
        Err(kind) => {
            let err = got.unwrap_err();
            assert_eq!(err.input_kind(), Some(kind), "{err:?}");
            assert_eq!(err.path(), Some(path.as_path()));
        }
    }
}

#[test]
fn prefix_reader_stops_at_the_limit_instead_of_refusing() {
    let t = tree();
    let big = t.path().join("big");
    assert_eq!(
        read_regular_prefix(&big, 4, ReadOptions::new()).unwrap(),
        b"xxxx"
    );
    assert_eq!(
        read_regular_prefix(&big, 100, ReadOptions::new()).unwrap(),
        [b'x'; 11]
    );
    let over = sparse_file(&t, MAX_DOCUMENT_BYTES + 1);
    assert_eq!(
        read_regular_prefix(&over, 3, ReadOptions::new()).unwrap(),
        [0; 3]
    );
}

#[rstest]
#[case::missing("missing", InputKind::NotFound)]
#[case::final_symlink("link", InputKind::Symlink)]
#[case::directory("d", InputKind::NotRegular)]
#[case::fifo("fifo", InputKind::NotRegular)]
fn prefix_reader_refuses_what_the_plain_reader_refuses(#[case] rel: &str, #[case] kind: InputKind) {
    let t = tree();
    let err = read_regular_prefix(&t.path().join(rel), 10, ReadOptions::new()).unwrap_err();
    assert_eq!(err.input_kind(), Some(kind), "{err:?}");
}

#[test]
fn plain_reader_needs_a_file_name() {
    for path in ["/", "a/..", ""] {
        let err = read_capped_regular(Path::new(path), 10, ReadOptions::new()).unwrap_err();
        assert_eq!(
            err.input_kind(),
            Some(InputKind::UnsafePath),
            "{path}: {err:?}"
        );
    }
}

#[test]
fn an_unreadable_leaf_directory_is_not_regular_for_both_readers() {
    if rustix::process::geteuid().is_root() {
        // Permissions do not apply to root.
        return;
    }
    let t = tree();
    let locked = t.path().join("locked");
    std::fs::create_dir(&locked).unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    let _unlock = Unlock(&locked);
    let confined = read_capped_regular_in(&root(&t), Path::new("locked"), 100).unwrap_err();
    let plain = read_capped_regular(&locked, 100, ReadOptions::new()).unwrap_err();
    assert_eq!(
        confined.input_kind(),
        Some(InputKind::NotRegular),
        "{confined:?}"
    );
    assert_eq!(plain.input_kind(), Some(InputKind::NotRegular), "{plain:?}");
}
