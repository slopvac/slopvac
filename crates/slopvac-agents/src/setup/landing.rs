//! Where a write finally lands, for comparing the targets of several harness installs and
//! a config before any of them is written.

use std::collections::VecDeque;
use std::ffi::OsString;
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
fn landing(path: &Path) -> Option<PathBuf> {
    let start = std::path::absolute(path).ok()?;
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
        let link = std::fs::symlink_metadata(&candidate)
            .ok()
            .filter(|m| m.file_type().is_symlink())
            .and_then(|_| std::fs::read_link(&candidate).ok());
        let Some(link) = link else {
            done = candidate;
            continue;
        };
        hops += 1;
        if hops > MAX_LINKS {
            return None;
        }
        for step in steps(&link).into_iter().rev() {
            pending.push_front(step);
        }
    }
    Some(done)
}

/// The key that two paths share when a write to each lands on one file: the [`landing`],
/// case folded. A case-insensitive file system takes names that differ only in case as one
/// file, so they share a key on every file system.
pub(super) fn key(path: &Path) -> Option<PathBuf> {
    landing(path).map(|at| PathBuf::from(at.to_string_lossy().to_lowercase()))
}

#[cfg(all(test, unix))]
mod tests {
    use super::landing;
    use std::os::unix::fs::symlink;

    #[test]
    fn a_dangling_chain_lands_where_it_ends() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::create_dir(root.join("a")).unwrap();
        symlink("../b", root.join("a/link")).unwrap();
        symlink(root.join("c/d.md"), root.join("b")).unwrap();
        assert_eq!(
            landing(&root.join("a/./link/../x/../")).unwrap(),
            root.join("c")
        );
        assert_eq!(landing(&root.join("a/link")).unwrap(), root.join("c/d.md"));
    }

    #[test]
    fn a_link_loop_lands_nowhere() {
        let dir = tempfile::tempdir().unwrap();
        symlink("b", dir.path().join("a")).unwrap();
        symlink("a", dir.path().join("b")).unwrap();
        assert_eq!(landing(&dir.path().join("a")), None);
    }
}
