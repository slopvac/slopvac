//! What the language server found of each file it watches or a build read, so it can tell later
//! that the file changed meanwhile, also when no watch reported the change.
//!
//! A client watches a file only once it has taken the registration for it: a change made
//! before that sends no event. When the client acknowledges a registration, the server
//! compares the stamp of each file it watches, and of each file a cached build read, with the
//! file on disk, and reloads for the files that differ (see `lsp_project`).

use std::collections::{BTreeMap, BTreeSet};
use std::fs::FileType;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// The largest file whose contents a stamp covers. The per-user plugin state stays below it:
/// the revocation cache is capped at 3 MiB. A larger file is told apart by its metadata
/// alone.
const MAX_STAMPED_BYTES: u64 = 4 << 20;

/// What one name held when a build began: the kind, the size, the change times and, on Unix,
/// the device and inode of the name itself, not followed; the target of a link; and a digest
/// of a regular file's bytes, so a rewrite in place within one clock tick still differs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Stamp {
    kind: FileType,
    len: u64,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    id: (u64, u64, i64, i64),
    target: Option<PathBuf>,
    digest: Option<u64>,
}

/// The stamp of each of `files`, `None` for a name that does not exist.
pub(crate) fn stamps(files: &BTreeSet<PathBuf>) -> BTreeMap<PathBuf, Option<Stamp>> {
    files
        .iter()
        .map(|file| (file.clone(), stamp(file)))
        .collect()
}

/// The files of `stamps` whose state on disk differs from their stamp now.
pub(crate) fn changed(stamps: &BTreeMap<PathBuf, Option<Stamp>>) -> Vec<PathBuf> {
    stamps
        .iter()
        .filter(|(file, was)| stamp(file) != **was)
        .map(|(file, _)| file.clone())
        .collect()
}

/// The stamp of the name `path`, not followed; `None` when nothing has that name.
pub(crate) fn stamp(path: &Path) -> Option<Stamp> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    let kind = meta.file_type();
    let target = if kind.is_symlink() {
        std::fs::read_link(path).ok()
    } else {
        None
    };
    let digest = if kind.is_file() {
        slopvac_fs::read_capped_regular(path, MAX_STAMPED_BYTES, slopvac_fs::ReadOptions::new())
            .ok()
            .map(|bytes| {
                let mut hasher = DefaultHasher::new();
                bytes.hash(&mut hasher);
                hasher.finish()
            })
    } else {
        None
    };
    Some(Stamp {
        kind,
        len: meta.len(),
        modified: meta.modified().ok(),
        #[cfg(unix)]
        id: {
            use std::os::unix::fs::MetadataExt as _;
            (meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec())
        },
        target,
        digest,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rewrite_of_the_same_size_a_replacement_and_a_removal_each_differ() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("record.json");
        std::fs::write(&file, "aaaa").unwrap();
        let before = stamps(&BTreeSet::from([file.clone()]));
        assert!(changed(&before).is_empty(), "an untouched file is the same");
        std::fs::write(&file, "bbbb").unwrap();
        assert_eq!(
            changed(&before),
            std::slice::from_ref(&file),
            "a rewrite in place"
        );
        let before = stamps(&BTreeSet::from([file.clone()]));
        let next = dir.path().join("next.json");
        std::fs::write(&next, "bbbb").unwrap();
        std::fs::rename(&next, &file).unwrap();
        assert_eq!(
            changed(&before),
            std::slice::from_ref(&file),
            "an atomic replacement"
        );
        let before = stamps(&BTreeSet::from([file.clone()]));
        std::fs::remove_file(&file).unwrap();
        assert_eq!(changed(&before), [file], "a removal");
    }

    #[cfg(unix)]
    #[test]
    fn a_link_pointed_elsewhere_differs() {
        let dir = tempfile::tempdir().unwrap();
        let link = dir.path().join("state");
        std::os::unix::fs::symlink("one", &link).unwrap();
        let before = stamps(&BTreeSet::from([link.clone()]));
        let next = dir.path().join("state.new");
        std::os::unix::fs::symlink("two", &next).unwrap();
        std::fs::rename(&next, &link).unwrap();
        assert_eq!(changed(&before), [link]);
    }
}
