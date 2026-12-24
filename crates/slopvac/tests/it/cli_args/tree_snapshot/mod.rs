//! Snapshots of a file tree, for the sentinel check of `tests/cli_args.rs`.
//!
//! A snapshot records each entry under a root by its path relative to the root: the kind,
//! the size, the permission bits, the SHA-256 of a file's bytes and the target of a
//! symlink. Links are never followed. [`diff`] names every entry that was added, removed or
//! changed between two snapshots.

use std::collections::BTreeMap;
use std::fmt;
use std::io;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// What an entry is. A symlink is recorded as a link, not as what it points to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    File,
    Dir,
    Symlink,
    Other,
}

/// One recorded entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Entry {
    pub(crate) kind: Kind,
    pub(crate) size: u64,
    pub(crate) mode: u32,
    /// The SHA-256 of a regular file's bytes.
    pub(crate) sha256: Option<[u8; 32]>,
    /// The target of a symlink, as stored in the link.
    pub(crate) link: Option<PathBuf>,
}

/// Every entry under a root, the root itself under the empty path.
pub(crate) type Snapshot = BTreeMap<PathBuf, Entry>;

/// A difference between two snapshots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Change {
    Added(PathBuf),
    Removed(PathBuf),
    /// The path, and the names of the fields that differ.
    Changed(PathBuf, Vec<&'static str>),
}

impl fmt::Display for Change {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Added(p) => write!(f, "added {}", p.display()),
            Self::Removed(p) => write!(f, "removed {}", p.display()),
            Self::Changed(p, fields) => {
                write!(f, "changed {} ({})", p.display(), fields.join(", "))
            }
        }
    }
}

/// Record every entry under `root`.
pub(crate) fn take(root: &Path) -> io::Result<Snapshot> {
    let mut out = Snapshot::new();
    walk(root, Path::new(""), &mut out)?;
    Ok(out)
}

fn walk(root: &Path, rel: &Path, out: &mut Snapshot) -> io::Result<()> {
    let path = root.join(rel);
    let meta = std::fs::symlink_metadata(&path)?;
    let file_type = meta.file_type();
    let kind = if file_type.is_symlink() {
        Kind::Symlink
    } else if file_type.is_dir() {
        Kind::Dir
    } else if file_type.is_file() {
        Kind::File
    } else {
        Kind::Other
    };
    let sha256 = if kind == Kind::File {
        Some(Sha256::digest(std::fs::read(&path)?).into())
    } else {
        None
    };
    let link = if kind == Kind::Symlink {
        Some(std::fs::read_link(&path)?)
    } else {
        None
    };
    out.insert(
        rel.to_path_buf(),
        Entry {
            kind,
            size: if kind == Kind::Dir { 0 } else { meta.size() },
            mode: meta.permissions().mode() & 0o7777,
            sha256,
            link,
        },
    );
    if kind == Kind::Dir {
        let mut names: Vec<_> = std::fs::read_dir(&path)?
            .map(|e| e.map(|e| e.file_name()))
            .collect::<io::Result<_>>()?;
        names.sort();
        for name in names {
            walk(root, &rel.join(name), out)?;
        }
    }
    Ok(())
}

/// Every change from `before` to `after`, in path order.
pub(crate) fn diff(before: &Snapshot, after: &Snapshot) -> Vec<Change> {
    let mut changes = Vec::new();
    for (path, old) in before {
        match after.get(path) {
            None => changes.push(Change::Removed(path.clone())),
            Some(new) => {
                let fields = changed_fields(old, new);
                if !fields.is_empty() {
                    changes.push(Change::Changed(path.clone(), fields));
                }
            }
        }
    }
    changes.extend(
        after
            .keys()
            .filter(|p| !before.contains_key(*p))
            .map(|p| Change::Added(p.clone())),
    );
    changes
}

fn changed_fields(old: &Entry, new: &Entry) -> Vec<&'static str> {
    let mut fields = Vec::new();
    if old.kind != new.kind {
        fields.push("kind");
    }
    if old.size != new.size {
        fields.push("size");
    }
    if old.mode != new.mode {
        fields.push("mode");
    }
    if old.sha256 != new.sha256 {
        fields.push("sha256");
    }
    if old.link != new.link {
        fields.push("link");
    }
    fields
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;

    use super::*;

    /// A tree with a file, a directory with a file, and a symlink.
    fn tree() -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("tree");
        let root = dir.path();
        fs::write(root.join("a.txt"), "alpha\n").expect("a.txt");
        fs::create_dir(root.join("dir")).expect("dir");
        fs::write(root.join("dir/b.txt"), "bravo\n").expect("b.txt");
        symlink("target-1", root.join("link")).expect("link");
        dir
    }

    fn changes_after(change: impl FnOnce(&Path)) -> Vec<Change> {
        let dir = tree();
        let before = take(dir.path()).expect("before");
        change(dir.path());
        diff(&before, &take(dir.path()).expect("after"))
    }

    #[test]
    fn an_untouched_tree_has_no_change() {
        assert_eq!(changes_after(|_| {}), []);
    }

    #[test]
    fn an_added_file_is_named() {
        let changes = changes_after(|root| fs::write(root.join("dir/new"), "").expect("new"));
        // The directory's own entry records no listing, so only the new path differs.
        assert_eq!(changes, [Change::Added("dir/new".into())]);
    }

    #[test]
    fn a_removed_file_is_named() {
        let changes = changes_after(|root| fs::remove_file(root.join("dir/b.txt")).expect("rm"));
        assert_eq!(changes, [Change::Removed("dir/b.txt".into())]);
    }

    #[test]
    fn a_same_size_content_change_is_caught_by_the_hash() {
        let changes = changes_after(|root| fs::write(root.join("a.txt"), "omega\n").expect("a"));
        assert_eq!(changes, [Change::Changed("a.txt".into(), vec!["sha256"])]);
    }

    #[test]
    fn a_mode_change_is_caught() {
        let changes = changes_after(|root| {
            fs::set_permissions(root.join("a.txt"), fs::Permissions::from_mode(0o600))
                .expect("chmod");
        });
        assert_eq!(changes, [Change::Changed("a.txt".into(), vec!["mode"])]);
    }

    #[test]
    fn a_symlink_retargeted_to_a_same_length_target_is_caught() {
        let changes = changes_after(|root| {
            fs::remove_file(root.join("link")).expect("unlink");
            symlink("target-2", root.join("link")).expect("relink");
        });
        assert_eq!(changes, [Change::Changed("link".into(), vec!["link"])]);
    }

    #[test]
    fn a_link_is_recorded_without_following_it() {
        let dir = tree();
        let snap = take(dir.path()).expect("snapshot");
        let link = &snap[Path::new("link")];
        assert_eq!(link.kind, Kind::Symlink);
        assert_eq!(link.link.as_deref(), Some(Path::new("target-1")));
        assert_eq!(link.sha256, None);
    }
}
