//! [`canonical_prefix`] gives the path on disk for the part that exists.

use std::fs;
use std::os::unix::fs::symlink;

use super::*;

/// A spelling that differs from the canonical one comes back canonical up to the first
/// missing component, and the missing rest keeps its spelling.
#[test]
fn the_canonical_prefix_resolves_the_spelling_of_what_exists() {
    let dir = tempfile::tempdir().unwrap();
    let top = fs::canonicalize(dir.path()).unwrap();
    fs::create_dir_all(top.join("real/dir")).unwrap();
    symlink(top.join("real"), top.join("spelled")).unwrap();

    assert_eq!(
        canonical_prefix(&top.join("spelled/dir/missing/base.toml")),
        top.join("real/dir/missing/base.toml")
    );
    assert_eq!(
        canonical_prefix(&top.join("spelled/dir")),
        top.join("real/dir")
    );
}
