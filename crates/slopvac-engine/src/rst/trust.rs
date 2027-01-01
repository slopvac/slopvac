//! Find an interpreter that is safe to run on untrusted documents.
//!
//! A repository can put an executable named `python3` where a `PATH` search finds it: an
//! activated virtual environment, `node_modules/.bin`, a directory a project tool adds. So
//! discovery trusts only directories the user controls:
//!
//! - A relative or empty `PATH` entry is skipped.
//! - An entry that resolves inside a project root (the repository being linted, or a
//!   directory the user asked to lint) is skipped. So is an interpreter whose symlink
//!   resolves there.
//! - A world-writable directory is skipped.
//!
//! The user can name an interpreter in `SLOPVAC_RST_CONVERTER`. It needs an absolute path
//! outside every project root. Project files never set it. A link inside a project root is
//! under the repository's control, so the path is refused when the file it resolves to, a
//! directory on the path as given, or any entry that resolving it looks up (each link and
//! each directory on the way) lies inside a project root.
//!
//! Whichever way it was found, the interpreter runs by the file the check resolved, so a link
//! that changes after the check does not change which file executes. The child still sees the
//! path as named in `argv[0]`, which a virtual environment needs to find its `pyvenv.cfg`. A
//! link on that path that is re-pointed after the check can still change the `pyvenv.cfg` and
//! the standard library that the interpreter loads. The check leaves such a link outside
//! every project root, so re-pointing it needs write access that the same user already has.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// Interpreter names, in order. The 2.x release read `rst2html`; 3.0 runs docutils through
/// the interpreter that has it.
pub const INTERPRETER_NAMES: [&str; 2] = ["python3", "python"];

/// The environment variable that names an interpreter.
pub const OVERRIDE_VARIABLE: &str = "SLOPVAC_RST_CONVERTER";

/// Why a candidate was not used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkipReason {
    /// The `PATH` entry is empty.
    EmptyEntry,
    /// The `PATH` entry is a relative path.
    RelativeEntry,
    /// The directory or the interpreter resolves inside a project root.
    InsideProject(PathBuf),
    /// Anyone can write to the directory.
    WorldWritable,
    /// The interpreter could not import docutils 0.21 or later.
    NoDocutils,
}

impl std::fmt::Display for SkipReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyEntry => {
                f.write_str(crate::messages::EnginePhrase::RstPathEmpty.as_static())
            }
            Self::RelativeEntry => {
                f.write_str(crate::messages::EnginePhrase::RstPathRelative.as_static())
            }
            Self::InsideProject(root) => write!(
                f,
                "{}",
                crate::messages::EngineDetails::RstInsideProject {
                    root: root.display().to_string()
                }
            ),
            Self::WorldWritable => {
                f.write_str(crate::messages::EnginePhrase::RstWorldWritable.as_static())
            }
            Self::NoDocutils => {
                f.write_str(crate::messages::EnginePhrase::RstNotImportable.as_static())
            }
        }
    }
}

/// A `PATH` entry or interpreter that was not used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skipped {
    /// The entry or interpreter.
    pub path: PathBuf,
    /// Why.
    pub reason: SkipReason,
}

/// An interpreter that passed the checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trusted {
    /// The file that runs: the one the check resolved, every link followed.
    pub program: PathBuf,
    /// The path as found or named. The child gets it as `argv[0]`, and reports show it.
    pub named: PathBuf,
}

impl Trusted {
    /// `named`, which resolves to `program`.
    #[must_use]
    pub const fn new(program: PathBuf, named: PathBuf) -> Self {
        Self { program, named }
    }
}

/// What discovery found.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Discovery {
    /// The interpreter to run.
    pub interpreter: Option<Trusted>,
    /// Everything it passed over.
    pub skipped: Vec<Skipped>,
}

/// Why an explicit interpreter is not usable.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OverrideError {
    /// The path is not absolute.
    #[error("{}", crate::messages::EnginePhrase::RstOverrideRelative.as_static())]
    NotAbsolute,
    /// The path is not an executable file.
    #[error("{}", crate::messages::EnginePhrase::RstOverrideNotExecutable.as_static())]
    NotExecutable,
    /// The interpreter resolves inside a project root.
    #[error("{}", crate::messages::override_inside(.0))]
    InsideProject(PathBuf),
}

/// Canonical forms of the project roots. A root that does not exist is dropped.
fn canonical_roots(roots: &[PathBuf]) -> Vec<PathBuf> {
    roots
        .iter()
        .filter_map(|r| std::fs::canonicalize(r).ok())
        .collect()
}

fn inside(path: &Path, roots: &[PathBuf]) -> Option<PathBuf> {
    roots.iter().find(|r| path.starts_with(r)).cloned()
}

/// Search `search_path` for the first interpreter the user can trust.
///
/// `usable` decides whether a candidate can import docutils; it is called at most once per
/// candidate, in order, and the first `true` wins.
pub fn discover(
    search_path: &OsStr,
    project_roots: &[PathBuf],
    mut usable: impl FnMut(&Trusted) -> bool,
) -> Discovery {
    let roots = canonical_roots(project_roots);
    let mut found = Discovery::default();
    let mut trusted: Vec<PathBuf> = Vec::new();
    for entry in std::env::split_paths(search_path) {
        if entry.as_os_str().is_empty() {
            found.skipped.push(Skipped {
                path: entry,
                reason: SkipReason::EmptyEntry,
            });
            continue;
        }
        if !entry.is_absolute() {
            found.skipped.push(Skipped {
                path: entry,
                reason: SkipReason::RelativeEntry,
            });
            continue;
        }
        let Ok(canonical) = std::fs::canonicalize(&entry) else {
            continue; // Not a directory that exists: nothing to report.
        };
        if let Some(root) = inside(&canonical, &roots) {
            found.skipped.push(Skipped {
                path: entry,
                reason: SkipReason::InsideProject(root),
            });
            continue;
        }
        if world_writable(&canonical) {
            found.skipped.push(Skipped {
                path: entry,
                reason: SkipReason::WorldWritable,
            });
            continue;
        }
        trusted.push(entry);
    }
    let candidates = INTERPRETER_NAMES.iter().flat_map(|name| {
        trusted
            .iter()
            .filter_map(move |dir| executable_in(dir, name))
    });
    for candidate in candidates.filter_map(|candidate| resolve_candidate(candidate, &roots)) {
        match candidate {
            Ok(trusted) if usable(&trusted) => {
                found.interpreter = Some(trusted);
                return found;
            }
            Ok(trusted) => found.skipped.push(Skipped {
                path: trusted.named,
                reason: SkipReason::NoDocutils,
            }),
            Err(skipped) => found.skipped.push(skipped),
        }
    }
    found
}

/// `candidate` with its links resolved, or why it is passed over. `None` when it no longer
/// resolves.
fn resolve_candidate(candidate: PathBuf, roots: &[PathBuf]) -> Option<Result<Trusted, Skipped>> {
    let real = std::fs::canonicalize(&candidate).ok()?;
    // A symlink can lead into the project even from a system directory.
    Some(match inside(&real, roots) {
        Some(root) => Err(Skipped {
            path: candidate,
            reason: SkipReason::InsideProject(root),
        }),
        None => Ok(Trusted::new(real, candidate)),
    })
}

/// Check an interpreter the user named.
///
/// The path is refused when the file it resolves to lies inside a project root, when a
/// directory on the path as given resolves inside one, and when resolving it looks up
/// anything inside one: the named file, each link it leads to, and each directory on the way,
/// relative targets and `..` included.
///
/// # Errors
/// Returns the reason the path cannot be trusted.
pub fn check_override(path: &Path, project_roots: &[PathBuf]) -> Result<Trusted, OverrideError> {
    if !path.is_absolute() {
        return Err(OverrideError::NotAbsolute);
    }
    let real = std::fs::canonicalize(path).map_err(|_| OverrideError::NotExecutable)?;
    if !is_executable(&real) {
        return Err(OverrideError::NotExecutable);
    }
    let roots = canonical_roots(project_roots);
    let steps = path
        .ancestors()
        .skip(1)
        .filter_map(|dir| std::fs::canonicalize(dir).ok());
    if let Some(root) = std::iter::once(real.clone())
        .chain(steps)
        .find_map(|step| inside(&step, &roots))
    {
        return Err(OverrideError::InsideProject(root));
    }
    let looked_up = resolution_lookups(path).map_err(|_| OverrideError::NotExecutable)?;
    if let Some(root) = looked_up.iter().find_map(|entry| inside(entry, &roots)) {
        return Err(OverrideError::InsideProject(root));
    }
    Ok(Trusted::new(real, path.to_owned()))
}

/// The most links [`resolution_lookups`] follows, as Linux's `MAXSYMLINKS`.
const MAX_LINKS: usize = 40;

/// One step of a path being resolved.
enum Step {
    /// The prefix and root of an absolute path.
    Root(PathBuf),
    Parent,
    Name(std::ffi::OsString),
}

fn steps(path: &Path) -> Vec<Step> {
    use std::path::Component;
    let mut steps = Vec::new();
    for component in path.components() {
        match component {
            Component::Prefix(_) | Component::RootDir => {
                if let Some(Step::Root(root)) = steps.last_mut() {
                    root.push(component);
                } else {
                    steps.push(Step::Root(PathBuf::from(component.as_os_str())));
                }
            }
            Component::CurDir => {}
            Component::ParentDir => steps.push(Step::Parent),
            Component::Normal(name) => steps.push(Step::Name(name.to_owned())),
        }
    }
    steps
}

/// Every entry that resolving `path` looks up, one component at a time as the kernel does,
/// each in the canonical form of its directory: the directories and links of the path as
/// given and of every link target it leads to.
///
/// # Errors
/// Fails when a component does not exist, or after [`MAX_LINKS`] links (a loop).
fn resolution_lookups(path: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut looked_up = Vec::new();
    let mut links = 0;
    // Holds no link: each link met is replaced by its target.
    let mut resolved = PathBuf::new();
    let mut pending = steps(path);
    pending.reverse();
    while let Some(step) = pending.pop() {
        match step {
            Step::Root(root) => resolved = root,
            Step::Parent => {
                resolved.pop();
            }
            Step::Name(name) => {
                looked_up.push(std::fs::canonicalize(&resolved)?.join(&name));
                let next = resolved.join(&name);
                if !std::fs::symlink_metadata(&next)?.file_type().is_symlink() {
                    resolved = next;
                    continue;
                }
                if links == MAX_LINKS {
                    return Err(std::io::Error::other("too many levels of links"));
                }
                links += 1;
                // A relative target resolves against `resolved`, the link's directory.
                pending.extend(steps(&std::fs::read_link(&next)?).into_iter().rev());
            }
        }
    }
    Ok(looked_up)
}

/// `dir/name` when it is an executable file.
fn executable_in(dir: &Path, name: &str) -> Option<PathBuf> {
    let extensions: &[&str] = if cfg!(windows) { &["", ".exe"] } else { &[""] };
    extensions.iter().find_map(|extension| {
        let path = dir.join(format!("{name}{extension}"));
        is_executable(&path).then_some(path)
    })
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_file())
}

#[cfg(unix)]
fn world_writable(dir: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(dir).is_ok_and(|m| m.permissions().mode() & 0o002 != 0)
}

#[cfg(not(unix))]
fn world_writable(_dir: &Path) -> bool {
    false
}
