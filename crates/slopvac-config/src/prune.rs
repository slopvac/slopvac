//! The directories a walk with no config skips: those that the built-in `exclude` list covers.

use std::path::Path;
use std::sync::OnceLock;

use ignore::gitignore::{Gitignore, GitignoreBuilder};

use crate::schema::DEFAULT_EXCLUDE;

/// Whether a walk that no config governs leaves out the directory `dir` below its root
/// `walk_root`. It answers from the directories that the built-in `exclude` list names, so the
/// walk prunes them instead of filtering their files afterwards. The root itself is never left
/// out. A config that sets `exclude` replaces the list, so a walk it governs does not ask.
#[must_use]
pub fn prunes_by_default(walk_root: &Path, dir: &Path) -> bool {
    static MATCHER: OnceLock<Gitignore> = OnceLock::new();
    let matcher = MATCHER.get_or_init(|| {
        let mut builder = GitignoreBuilder::new("");
        for pattern in DEFAULT_EXCLUDE {
            // The list is fixed and its globs compile; a failure would only drop one entry.
            let _ = builder.add_line(None, pattern);
        }
        builder.build().unwrap_or_else(|_| Gitignore::empty())
    });
    let Some(rel) = dir
        .strip_prefix(walk_root)
        .ok()
        .filter(|rel| !rel.as_os_str().is_empty())
    else {
        return false;
    };
    // Every default entry that names a directory is `**/<name>/**`, which matches a path inside
    // the directory and not the directory itself: probe one child.
    matcher
        .matched_path_or_any_parents(rel.join("x"), false)
        .is_ignore()
}
