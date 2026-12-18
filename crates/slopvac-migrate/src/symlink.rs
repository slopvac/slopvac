//! Which symlinks on the path to a config the comparison refuses (`docs/contract/config.md`,
//! section 5). A link outside the project that resolves to a proper ancestor of the project
//! root is an alias for a directory that the root already sits in, so it does not count. The
//! hosted Linux runners reach their workspace through one, as macOS reaches `/tmp`.

use std::fs;
use std::path::{Path, PathBuf};

/// The first symlink on the way to `file`, from the top down: a directory above it or the file
/// itself. A link outside the project whose target is a proper ancestor of `root` does not
/// count, wherever it sits on the path. A link inside the project always counts, whatever it
/// points to. `root` is canonical. The link is returned with its parent canonicalized and its
/// name kept, so a link reached through an alias shows under the canonical project root.
#[must_use]
pub fn symlink_on_path(file: &Path, root: &Path) -> Option<PathBuf> {
    let mut path = PathBuf::new();
    file.components().find_map(|part| {
        path.push(part);
        let is_link = fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink());
        (is_link && !ancestor_alias(&path, root)).then(|| canonical_parent_join(&path))
    })
}

/// Whether `link` lies outside the project and resolves to a proper ancestor of `root`.
fn ancestor_alias(link: &Path, root: &Path) -> bool {
    let to_ancestor =
        fs::canonicalize(link).is_ok_and(|canon| canon != root && root.starts_with(canon));
    let outside = link
        .parent()
        .map(fs::canonicalize)
        .is_some_and(|parent| parent.is_ok_and(|parent| !parent.starts_with(root)));
    to_ancestor && outside
}

/// `link` with its parent canonicalized and the link name kept. The link itself is not
/// resolved. When the parent cannot be resolved, `link` is returned as it is.
fn canonical_parent_join(link: &Path) -> PathBuf {
    match (link.parent().map(fs::canonicalize), link.file_name()) {
        (Some(Ok(parent)), Some(name)) => parent.join(name),
        _ => link.to_path_buf(),
    }
}
