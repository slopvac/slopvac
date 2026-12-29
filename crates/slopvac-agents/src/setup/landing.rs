//! Where a write finally lands, for comparing the targets of several harness installs and
//! a config before any of them is written.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

/// The most links one path may pass through, as `Project::resolve` allows.
const MAX_LINKS: usize = 40;

enum Step {
    Root(PathBuf),
    Up,
    Name(OsString),
}

fn steps(path: &Path) -> Vec<Step> {
    let mut out = Vec::new();
    for c in path.components() {
        match c {
            Component::Prefix(_) | Component::RootDir => {
                let mut root = out
                    .pop()
                    .and_then(|s| match s {
                        Step::Root(r) => Some(r),
                        _ => None,
                    })
                    .unwrap_or_default();
                root.push(c.as_os_str());
                out.push(Step::Root(root));
            }
            Component::CurDir => {}
            Component::ParentDir => out.push(Step::Up),
            Component::Normal(name) => out.push(Step::Name(name.to_owned())),
        }
    }
    out
}

/// The absolute path a write to `path` reaches: every link followed, a dangling one and a
/// link that leaves the project too, and a missing rest taken as spelled. A relative `path`
/// is taken from the working directory. `None` when the links loop, since such a path names
/// no file that a write could reach.
///
/// It reads the links once and writes nothing, so a later change can still move a target;
/// each install checks its own targets again before it writes.
///
/// # Errors
/// A lookup that fails for any reason but a missing name, such as a path longer than
/// `PATH_MAX`, since the name may still be a link. A name below a file that is no directory
/// is missing.
fn landing(path: &Path) -> std::io::Result<Option<PathBuf>> {
    let start = std::path::absolute(path)?;
    let mut pending: VecDeque<Step> = steps(&start).into();
    let mut done = PathBuf::new();
    let mut hops = 0;
    while let Some(step) = pending.pop_front() {
        let name = match step {
            Step::Root(root) => {
                done = root;
                continue;
            }
            Step::Up => {
                done.pop();
                continue;
            }
            Step::Name(name) => name,
        };
        let candidate = done.join(&name);
        let is_link = match std::fs::symlink_metadata(&candidate) {
            Ok(m) => m.file_type().is_symlink(),
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => false,
            Err(e) => return Err(e),
        };
        if !is_link {
            done = candidate;
            continue;
        }
        hops += 1;
        if hops > MAX_LINKS {
            return Ok(None);
        }
        let link = std::fs::read_link(&candidate)?;
        for step in steps(&link).into_iter().rev() {
            pending.push_front(step);
        }
    }
    Ok(Some(done))
}

/// The key that two paths share when a write to each lands on one file: the [`landing`],
/// each name in Unicode full case folding. A case-insensitive file system takes names that
/// differ only in case as one file, so they share a key on every file system. A name that is
/// not UTF-8 stays as its bytes, so two such names never share a key.
///
/// # Errors
/// As [`landing`].
pub(super) fn key(path: &Path) -> std::io::Result<Option<PathBuf>> {
    Ok(landing(path)?.map(|at| {
        at.components()
            .map(|c| match c.as_os_str().to_str() {
                Some(name) => OsString::from(caseless::default_case_fold_str(name)),
                None => c.as_os_str().to_owned(),
            })
            .collect()
    }))
}

#[cfg(all(test, unix))]
mod tests {
    use super::{key, landing};
    use std::os::unix::fs::symlink;

    #[test]
    fn a_dangling_chain_lands_where_it_ends() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::create_dir(root.join("a")).unwrap();
        symlink("../b", root.join("a/link")).unwrap();
        symlink(root.join("c/d.md"), root.join("b")).unwrap();
        assert_eq!(
            landing(&root.join("a/./link/../x/../")).unwrap().unwrap(),
            root.join("c")
        );
        assert_eq!(
            landing(&root.join("a/link")).unwrap().unwrap(),
            root.join("c/d.md")
        );
    }

    #[test]
    fn a_link_loop_lands_nowhere() {
        let dir = tempfile::tempdir().unwrap();
        symlink("b", dir.path().join("a")).unwrap();
        symlink("a", dir.path().join("b")).unwrap();
        assert_eq!(landing(&dir.path().join("a")).unwrap(), None);
    }

    #[test]
    fn a_lookup_that_fails_but_not_for_a_missing_name_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        assert!(landing(&dir.path().join("n".repeat(300))).is_err());
        assert!(landing(&dir.path().join("missing/x.md")).unwrap().is_some());
        let root = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::write(root.join("file"), "").unwrap();
        assert_eq!(
            landing(&root.join("file/x.md")).unwrap(),
            Some(root.join("file/x.md"))
        );
    }

    #[test]
    fn names_equal_under_full_case_folding_share_a_key() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            key(&dir.path().join("AGENTſ.md")).unwrap(),
            key(&dir.path().join("agents.md")).unwrap()
        );
        assert_ne!(
            key(&dir.path().join("AGENTS.md")).unwrap(),
            key(&dir.path().join("AGENT.md")).unwrap()
        );
    }

    #[test]
    fn distinct_names_that_are_not_utf8_keep_distinct_keys() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join(OsStr::from_bytes(b"A\xff.md"));
        let b = dir.path().join(OsStr::from_bytes(b"A\xfe.md"));
        assert_ne!(key(&a).unwrap(), key(&b).unwrap());
    }
}
