//! `common::scratch` removes its directory when the test is done with it.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

mod common;

#[test]
fn the_scratch_directory_is_removed_on_drop() {
    let dir = common::scratch("drop-removes");
    let root = dir.to_path_buf();
    std::fs::write(root.join("f"), b"x").unwrap();
    assert!(root.is_dir());

    drop(dir);

    assert!(!root.exists(), "{} was left behind", root.display());
}
