//! The repository bounds of an `extends` file compare its canonical path.

use std::fs;

use super::*;

/// A resolved path that reaches the repository through a spelling the bounds do not share,
/// here `x/..`, is canonicalized before the prefix check, so a file inside the repository is
/// read and not reported as outside it.
#[test]
fn the_repository_prefix_check_compares_the_canonical_path() {
    let dir = tempfile::tempdir().unwrap();
    let top = fs::canonicalize(dir.path()).unwrap();
    fs::create_dir_all(top.join("repo/.git")).unwrap();
    fs::create_dir_all(top.join("repo/proj/shared")).unwrap();
    fs::create_dir_all(top.join("x")).unwrap();
    fs::write(top.join("repo/proj/shared/base.toml"), "").unwrap();
    let bounds = Bounds::of(fs::canonicalize(top.join("repo/proj")).unwrap());

    let spelled = top
        .join("x")
        .join("..")
        .join("repo")
        .join("proj")
        .join("shared")
        .join("base.toml");
    let checked = bounds.check_resolved(&spelled, &spelled).unwrap();
    assert_eq!(
        checked,
        fs::canonicalize(top.join("repo/proj/shared/base.toml")).unwrap()
    );
}
