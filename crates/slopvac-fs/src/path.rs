//! Lexical path handling: normalise and display with redaction.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

/// The marker that replaces the directory part of a path outside the project root.
pub const EXTERNAL: &str = "<external>";

/// Resolve `.` and `..` without touching the filesystem.
///
/// - `..` removes the preceding normal component.
/// - `..` at the root is dropped, so `/..` is `/` and an absolute path never escapes the root.
/// - A relative path keeps the `..` it cannot resolve: `../a` stays `../a`, and `a/../..` is `..`.
/// - An empty result is `.`.
///
/// Symlinks are not followed, so the result can differ from the real location.
#[must_use]
pub fn lexical_normalize(path: &Path) -> PathBuf {
    let mut stack: Vec<Component<'_>> = Vec::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => match stack.last() {
                Some(Component::Normal(_)) => {
                    stack.pop();
                }
                Some(Component::RootDir | Component::Prefix(_)) => {}
                _ => stack.push(component),
            },
            other => stack.push(other),
        }
    }
    if stack.is_empty() {
        return PathBuf::from(".");
    }
    stack.iter().map(|c| c.as_os_str()).collect()
}

/// Show `path` for a message, log or report without leaking where the project lives.
///
/// This is the redaction of docs/contract/policies.md section 1.7. Both paths are normalised
/// lexically first. Then:
///
/// - a path under `root` shows relative to it, with `/` separators; the root itself is `.`;
/// - a relative path that stays below its own start shows as given, because it is already
///   root-relative;
/// - any other path shows as `<external>/<file name>`, or `<external>` when it has no file name.
///   That covers an absolute path outside the root and a relative path that climbs out with `..`.
#[must_use]
pub fn display_under_root(path: &Path, root: &Path) -> String {
    let path = lexical_normalize(path);
    let root = lexical_normalize(root);
    let rel = if root == Path::new(".") {
        // An empty or `.` root is the working directory: a relative path is already below it.
        path.is_relative().then(|| path.clone())
    } else if path.is_absolute() == root.is_absolute() {
        match path.strip_prefix(&root) {
            Ok(rel) => Some(rel.to_path_buf()),
            Err(_) => None,
        }
    } else if path.is_relative() {
        Some(path.clone())
    } else {
        None
    };
    if let Some(rel) = rel
        && !matches!(rel.components().next(), Some(Component::ParentDir))
    {
        return join_slash(&rel);
    }
    display_external(&path)
}

/// Show `path` as outside every project: `<external>/<file name>`, or `<external>` when it has
/// no file name. The path is normalised lexically first.
///
/// [`display_under_root`] gives a path outside the root the same form. Call this function when
/// the path is known to be outside every project, such as a file in a per-user directory.
#[must_use]
pub fn display_external(path: &Path) -> String {
    match lexical_normalize(path).file_name() {
        Some(name) => format!("{EXTERNAL}/{}", name.to_string_lossy()),
        None => EXTERNAL.to_owned(),
    }
}

/// Show an absolute `path` like [`display_under_root`], but classify it by where it really is.
///
/// A lexical fold cancels `link/..` even when `link` is a symlink, so it can place a path in
/// the project that lives elsewhere. This function resolves the longest existing ancestor of
/// each path with the operating system and appends the components that do not exist, then
/// compares the two physical paths. It fails closed. The path shows as `<external>/<file name>`
/// (or `<external>` with no file name) when:
///
/// - the path or the root is relative;
/// - the unresolved suffix holds a `..` component, because the result would depend on a
///   directory that does not exist;
/// - a component of the unresolved suffix is a symlink, dangling or not;
/// - the operating system reports an error other than "not found".
///
/// One dangling link is the exception. When `path` is itself a link to a missing file, and that
/// target places inside `root`, the link shows under its own name.
#[must_use]
pub fn display_physical(path: &Path, root: &Path) -> String {
    let Some(root) = resolve_physical(root) else {
        return display_external(path);
    };
    match resolve_physical(path).or_else(|| dangling_link(path, &root)) {
        Some(path) => display_under_root(&path, &root),
        None => display_external(path),
    }
}

/// `path`, a link to a missing file, as a name in its resolved directory. `None` unless the
/// target places inside the resolved `root`: a link to a link, or to a `..` after a missing
/// name, stays unplaced.
fn dangling_link(path: &Path, root: &Path) -> Option<PathBuf> {
    let target = std::fs::read_link(path).ok()?;
    let parent = resolve_physical(path.parent()?)?;
    resolve_physical(&parent.join(target)).filter(|target| target.starts_with(root))?;
    Some(parent.join(path.file_name()?))
}

/// The physical form of an absolute `path`, or `None` when it cannot be placed with certainty.
///
/// The rules are those of [`display_physical`], without its dangling-link exception. Callers that already hold a canonical path need
/// not call this; [`display_under_root`] compares two canonical paths without touching the
/// filesystem.
#[must_use]
pub fn resolve_physical(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() {
        return None;
    }
    let mut existing = path.to_path_buf();
    let mut tail: Vec<OsString> = Vec::new();
    let real = loop {
        match existing.canonicalize() {
            Ok(real) => break real,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // `..` and `.` have no file name: keep them in the tail as written.
                let component = existing.components().next_back()?.as_os_str().to_owned();
                tail.push(component);
                if !existing.pop() {
                    return None;
                }
            }
            Err(_) => return None,
        }
    };
    tail.reverse();
    let mut walked = real.clone();
    let mut missing = false;
    for component in &tail {
        if component == ".." {
            return None;
        }
        walked.push(component);
        if missing {
            continue;
        }
        match std::fs::symlink_metadata(&walked) {
            Ok(meta) if meta.file_type().is_symlink() => return None,
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => missing = true,
            Err(_) => return None,
        }
    }
    Some(lexical_normalize(&walked))
}

/// A path that [`resolve_stepwise`] resolved one component at a time.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Stepwise {
    /// The file the path names. Every directory in it is a real directory, apart from a tail
    /// of names that do not exist yet. The last component is never followed.
    pub path: PathBuf,
    /// The directory that holds each link the path went through, in the order followed.
    pub links: Vec<PathBuf>,
    /// Each link the path went through, under the path it was found at, in the order
    /// followed: a change of one of them changes the file the path names.
    pub followed: Vec<PathBuf>,
    /// Whether a directory before the last component did not exist. The kernel fails to open
    /// such a path, even when a later `..` leads back to a directory that exists, so a reader
    /// treats the file as missing. A writer that creates missing parents can still use
    /// [`Stepwise::path`], which applies `..` after the missing directory to the names.
    pub through_missing: bool,
}

/// The most links one [`resolve_stepwise`] call follows, the `ELOOP` limit of Linux.
pub const MAX_LINKS: usize = 40;

/// Resolve `path` against the absolute directory `base` the way the kernel opens it, one
/// component at a time.
///
/// `..` leaves the directory reached so far, and a link before the last component is
/// followed to its target before any later component applies, so `link/../f` names `f` beside
/// the link's target. [`Stepwise::links`] records where each link sat, so a caller can refuse
/// links by location. The last component is not followed. Once a directory is missing,
/// [`Stepwise::through_missing`] is set and the rest of the path applies to the names alone,
/// until a `..` leads back to a directory that exists.
///
/// Like [`write_atomic`](crate::write_atomic), the result describes the tree at the time of
/// the call (residual risk R6); a caller that writes through it confines the write again.
///
/// # Errors
/// `NotADirectory` when a component before the last one is not a directory or a link, the
/// error of a failed look-up or link read, and `ELOOP` past [`MAX_LINKS`] links.
pub fn resolve_stepwise(base: &Path, path: &Path) -> std::io::Result<Stepwise> {
    resolve(base, path, AfterMissing::ByName)
}

/// Resolve `path` like [`resolve_stepwise`], but stop at the first directory before the last
/// component that does not exist.
///
/// A reader uses this. The kernel fails to open such a path, whatever follows the missing
/// directory, so the rest of the path is not looked up: a later `..` and a link loop after it
/// cannot change the answer. On that stop, [`Stepwise::through_missing`] is set and
/// [`Stepwise::path`] is the missing directory. A path without a missing directory resolves as
/// with [`resolve_stepwise`].
///
/// # Errors
/// The errors of [`resolve_stepwise`], for the components before the missing directory.
pub fn resolve_stepwise_existing(base: &Path, path: &Path) -> std::io::Result<Stepwise> {
    resolve(base, path, AfterMissing::Stop)
}

/// What [`resolve`] does after a directory that does not exist.
#[derive(Clone, Copy, PartialEq, Eq)]
enum AfterMissing {
    /// Apply the rest of the path to the names, as a writer that creates parents needs.
    ByName,
    /// Return at the missing directory, as a reader needs.
    Stop,
}

fn resolve(base: &Path, path: &Path, after_missing: AfterMissing) -> std::io::Result<Stepwise> {
    let mut at = if path.is_absolute() {
        PathBuf::new()
    } else {
        base.to_path_buf()
    };
    let mut left: VecDeque<OsString> = component_names(path).collect();
    let mut missing = false;
    let mut through_missing = false;
    let mut links = Vec::new();
    let mut followed = Vec::new();
    while let Some(name) = left.pop_front() {
        if name == ".." {
            at.pop();
            // `..` out of a missing directory can reach one that exists again.
            missing = missing && std::fs::symlink_metadata(&at).is_err();
            continue;
        }
        if name == "/" {
            at = PathBuf::from("/");
            continue;
        }
        let next = at.join(&name);
        if missing || left.is_empty() {
            at = next;
            continue;
        }
        match std::fs::symlink_metadata(&next) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                missing = true;
                through_missing = true;
                at = next;
                if after_missing == AfterMissing::Stop {
                    break;
                }
            }
            Err(e) => return Err(e),
            Ok(meta) if meta.is_dir() => at = next,
            Ok(meta) if meta.file_type().is_symlink() => {
                if links.len() == MAX_LINKS {
                    let eloop = rustix::io::Errno::LOOP.raw_os_error();
                    return Err(std::io::Error::from_raw_os_error(eloop));
                }
                let target = std::fs::read_link(&next)?;
                for part in component_names(&target).rev() {
                    left.push_front(part);
                }
                links.push(at.clone());
                followed.push(next);
            }
            Ok(_) => return Err(std::io::ErrorKind::NotADirectory.into()),
        }
    }
    Ok(Stepwise {
        path: at,
        links,
        followed,
        through_missing,
    })
}

/// The components of `path` as names: `/` for the root, `..` for a parent, and no `.`.
fn component_names(path: &Path) -> impl DoubleEndedIterator<Item = OsString> + '_ {
    path.components().filter_map(|c| match c {
        Component::CurDir => None,
        Component::RootDir | Component::Prefix(_) => Some("/".into()),
        Component::ParentDir => Some("..".into()),
        Component::Normal(name) => Some(name.to_os_string()),
    })
}

fn join_slash(rel: &Path) -> String {
    let parts: Vec<OsString> = rel
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_owned()),
            _ => None,
        })
        .collect();
    if parts.is_empty() {
        return ".".to_owned();
    }
    parts
        .iter()
        .map(|p| p.to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn display_physical_sees_through_a_symlinked_parent() {
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path().canonicalize().unwrap();
        let proj = top.join("base").join("proj");
        let sub = top.join("secret").join("sub");
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::create_dir_all(&sub).unwrap();
        std::os::unix::fs::symlink(&sub, top.join("base").join("link")).unwrap();
        let via_link = top.join("base/link/../proj/private/missing.md");
        // Lexically this is inside the project; physically it is below `secret`.
        assert_eq!(display_under_root(&via_link, &proj), "private/missing.md");
        assert_eq!(display_physical(&via_link, &proj), "<external>/missing.md");
        assert_eq!(
            display_physical(&proj.join("docs/./a.md"), &proj),
            "docs/a.md"
        );
        assert_eq!(
            display_physical(Path::new("relative.md"), &proj),
            "<external>/relative.md"
        );
    }

    #[cfg(unix)]
    #[test]
    fn display_physical_fails_closed_on_an_unresolved_suffix() {
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path().canonicalize().unwrap();
        let root = top.join("base");
        std::fs::create_dir_all(&root).unwrap();
        std::os::unix::fs::symlink(top.join("nowhere"), root.join("dangling")).unwrap();
        for (given, want) in [
            // `missing/..` cancels lexically to a path inside the root; the suffix has `..`.
            ("missing/../x.md", "<external>/x.md"),
            // A dangling link in the suffix hides where `..` would lead.
            ("dangling/../x.md", "<external>/x.md"),
            ("dangling/inner/x.md", "<external>/x.md"),
            // A plain unresolved suffix is still shown below the root.
            ("missing/inner/x.md", "missing/inner/x.md"),
        ] {
            assert_eq!(display_physical(&root.join(given), &root), want, "{given}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn display_physical_names_a_dangling_link_that_stays_inside() {
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path().canonicalize().unwrap();
        let root = top.join("base");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        for (link, target, want) in [
            ("in", "nowhere", "in"),
            ("sub/in", "nowhere", "sub/in"),
            ("up", "../nowhere", "<external>/up"),
            ("dots", "missing/../nowhere", "<external>/dots"),
            // A link to a link is not followed.
            ("chain", "in", "<external>/chain"),
        ] {
            std::os::unix::fs::symlink(target, root.join(link)).unwrap();
            assert_eq!(display_physical(&root.join(link), &root), want, "{link}");
        }
    }

    #[test]
    fn normalise_cases() {
        for (input, want) in [
            ("/a/./b/../c", "/a/c"),
            ("/..", "/"),
            ("/../../a", "/a"),
            ("/a/../..", "/"),
            ("a/b/..", "a"),
            ("a/..", "."),
            ("../a", "../a"),
            ("a/../..", ".."),
            ("../../a/..", "../.."),
            ("", "."),
            ("./.", "."),
            ("a//b/", "a/b"),
        ] {
            assert_eq!(
                lexical_normalize(Path::new(input)),
                Path::new(want),
                "{input}"
            );
        }
    }

    #[test]
    fn display_cases() {
        let root = "/work/proj";
        for (path, want) in [
            ("/work/proj/docs/a.md", "docs/a.md"),
            ("/work/proj", "."),
            ("/work/proj/./docs/../a.md", "a.md"),
            ("/etc/passwd", "<external>/passwd"),
            ("/work/other/a.md", "<external>/a.md"),
            ("/work/proj/../secret/k.md", "<external>/k.md"),
            ("/work/projx/a.md", "<external>/a.md"),
            ("/", "<external>"),
            ("docs/a.md", "docs/a.md"),
            ("../a.md", "<external>/a.md"),
            ("..", "<external>"),
            ("a/../../b/c.md", "<external>/c.md"),
        ] {
            assert_eq!(
                display_under_root(Path::new(path), Path::new(root)),
                want,
                "{path}"
            );
        }
    }

    #[test]
    fn display_with_cwd_root() {
        for root in ["", "."] {
            for (path, want) in [
                ("docs/a.md", "docs/a.md"),
                (".", "."),
                ("./docs/../a.md", "a.md"),
                ("../a.md", "<external>/a.md"),
                ("/abs/a.md", "<external>/a.md"),
            ] {
                assert_eq!(
                    display_under_root(Path::new(path), Path::new(root)),
                    want,
                    "{root:?} {path}"
                );
            }
        }
    }

    #[test]
    fn display_with_relative_root() {
        assert_eq!(
            display_under_root(Path::new("a/b.md"), Path::new("a")),
            "b.md"
        );
        assert_eq!(
            display_under_root(Path::new("c/b.md"), Path::new("a")),
            "<external>/b.md"
        );
    }
}
