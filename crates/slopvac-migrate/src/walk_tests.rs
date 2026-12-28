//! A held built-in directory that changed between the walk that held it and its opening.

use std::fs;

use rstest::rstest;

use super::*;
use crate::capped::Listed;
use crate::limits::Limits;

/// The walk of `root`, with its budget and warnings, for a test that opens a held directory.
fn discovered(root: &Path) -> (Tree, Budget, Capped) {
    let mut budget = Budget::new(Limits::default());
    let mut warnings = Capped::new(Listed::Warnings);
    let tree = discover(root, &mut budget, &mut warnings).unwrap();
    (tree, budget, warnings)
}

/// A held directory that became part of a nested repository after the walk held it, as its root
/// or below a directory that did, is not opened: the boundary is checked again on the way to the
/// directory when it opens.
#[rstest]
#[case::held_directory("sub/vendor")]
#[case::enclosing_directory("sub")]
fn a_held_directory_that_entered_a_repository_is_not_opened(#[case] repository: &str) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let held = root.join("sub/vendor");
    fs::create_dir_all(&held).unwrap();
    fs::write(held.join("a.md"), "Text\n").unwrap();
    fs::write(held.join("slopvac.toml"), "").unwrap();
    let (mut tree, mut budget, mut warnings) = discovered(root);
    assert_eq!(tree.held, std::slice::from_ref(&held));

    fs::create_dir(root.join(repository).join(".git")).unwrap();
    extend(root, &held, &mut budget, &mut warnings, &mut tree).unwrap();

    assert!(tree.docs.is_empty(), "{:?}", tree.docs);
    assert!(
        tree.dirs.iter().all(|d| !d.path.starts_with(&held)),
        "{:?}",
        tree.dirs
    );
}

/// A held directory swapped for a link to a directory after the walk held it is not opened, so
/// the walk does not follow the link out of the tree.
#[cfg(unix)]
#[test]
fn a_held_directory_swapped_for_a_link_is_not_opened() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("vendor")).unwrap();
    fs::write(outside.path().join("a.md"), "Text\n").unwrap();
    let (mut tree, mut budget, mut warnings) = discovered(root);
    assert_eq!(tree.held, [root.join("vendor")]);

    fs::remove_dir(root.join("vendor")).unwrap();
    std::os::unix::fs::symlink(outside.path(), root.join("vendor")).unwrap();
    extend(
        root,
        &root.join("vendor"),
        &mut budget,
        &mut warnings,
        &mut tree,
    )
    .unwrap();

    assert!(tree.docs.is_empty(), "{:?}", tree.docs);
}
