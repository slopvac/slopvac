//! The directories a walk leaves out instead of entering: those that the effective `exclude`
//! covers, when no re-include (`!`) pattern could match a path beneath them.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use ignore::gitignore::{Gitignore, GitignoreBuilder};

use crate::discover::FILE_NAME;
use crate::load::LoadedConfig;
use crate::schema::DEFAULT_EXCLUDE;

/// A name no real file carries, probed as a child of a directory to ask whether `exclude`
/// covers everything inside it. The default entries are `**/<name>/**`, which match a path
/// inside the directory and not the directory itself.
const PROBE: &str = "\u{1}slopvac-prune-probe";

/// The pruning of directory walks. [`DirPruner::for_walk`] binds it to the root of one walk.
///
/// A directory is pruned only when every file below it is governed by a config that is known
/// and that excludes it. The rule has four parts:
///
/// 1. The governing config of the directory is the one a file in it would find: the nearest
///    `slopvac.toml` going up, ending at a `.git`, as [`Discovery::nearest`](crate::Discovery)
///    finds it. It is known when it is one of the configs the pruner was given, or when none
///    governs (the built-in list applies). A config the pruner was not given, a 2.x config and
///    a config that failed to load make it unknown, and nothing is pruned.
/// 2. The governing `exclude` covers the directory and no `!` pattern could match a path
///    beneath it. A `!` pattern could match when it has no literal path prefix (`!*.md`,
///    `!**/keep`), names a file at any depth (`!keep.md`), or its literal prefix
///    (`!target/keep/**` has `target/keep`) lies on the directory's path. The patterns are the
///    matcher's own, after it trims trailing whitespace.
/// 3. Nothing below the directory can change the governing config: no `slopvac.toml`, 2.x
///    config, or `.git` (a boundary, when a config governs) lies in its subtree. Such a
///    directory is entered, and the per-file filter decides.
/// 4. A directory that cannot be read has no documents to check, so it is pruned without
///    being entered.
#[derive(Clone)]
pub struct DirPruner {
    /// A config named with `--config`: it governs every file and no marker changes that.
    fixed: Option<Known>,
    /// The configs that discovery found and loaded for the walks.
    known: Vec<Known>,
}

#[derive(Clone)]
struct Known {
    config: Arc<LoadedConfig>,
    /// The real path of the config's directory.
    root: PathBuf,
}

impl Known {
    fn new(config: Arc<LoadedConfig>) -> Self {
        let root = fs::canonicalize(&config.root).unwrap_or_else(|_| config.root.clone());
        Self { config, root }
    }

    /// Whether this config prunes `real_dir`, a real path.
    fn prunes(&self, real_dir: &Path) -> bool {
        real_dir
            .strip_prefix(&self.root)
            .is_ok_and(|rel| self.config.prunes_dir(rel))
    }
}

/// What governs the files of one directory.
enum Governing {
    Config(Known),
    /// No config: the built-in list.
    Defaults,
    /// A config that is not known, a 2.x config or a failed load.
    Unknown,
}

impl fmt::Debug for DirPruner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DirPruner")
    }
}

impl DirPruner {
    /// A pruner for walks whose files find their config by discovery. `known` holds the config
    /// that each walk root found. A walk root whose config failed to load is not among them, and
    /// its walk prunes nothing.
    #[must_use]
    pub fn new(known: impl IntoIterator<Item = Arc<LoadedConfig>>) -> Self {
        Self {
            fixed: None,
            known: known.into_iter().map(Known::new).collect(),
        }
    }

    /// A pruner for a run that names its config with `--config`: that config governs every file.
    #[must_use]
    pub fn fixed(config: Arc<LoadedConfig>) -> Self {
        Self {
            fixed: Some(Known::new(config)),
            known: Vec::new(),
        }
    }

    /// The config that governs the files of `real_dir`, as discovery finds it.
    fn governing(&self, real_dir: &Path) -> Governing {
        if let Some(fixed) = &self.fixed {
            return Governing::Config(fixed.clone());
        }
        let mut cur = Some(real_dir);
        while let Some(dir) = cur {
            if dir.join(FILE_NAME).is_file() {
                return self
                    .known
                    .iter()
                    .find(|k| k.root == dir)
                    .map_or(Governing::Unknown, |k| Governing::Config(k.clone()));
            }
            if holds_legacy_config(dir) {
                return Governing::Unknown;
            }
            if dir.join(".git").exists() {
                return Governing::Defaults;
            }
            cur = dir.parent();
        }
        Governing::Defaults
    }

    /// Whether the walk may leave out `dir`, which `rel` places below the walk root.
    fn safe_to_prune(&self, dir: &Path, rel: &Path) -> bool {
        let Ok(resolved) = fs::canonicalize(dir) else {
            return false;
        };
        match self.governing(&resolved) {
            Governing::Config(known) => {
                known.prunes(&resolved)
                    && (self.fixed.is_some() || !holds_nested_boundary(&resolved, true))
            }
            Governing::Defaults => {
                prunes(defaults(), &[], rel) && !holds_nested_boundary(&resolved, false)
            }
            Governing::Unknown => false,
        }
    }

    /// The pruner of one walk of `walk_root`, spelled as the walker is given it: the paths the
    /// walk yields start with it. The root itself is never pruned.
    #[must_use]
    pub fn for_walk(&self, walk_root: &Path) -> WalkPruner {
        let walk_root: PathBuf = walk_root.to_path_buf();
        let never = || WalkPruner(Arc::new(|_| false));
        let Ok(real_root) = fs::canonicalize(&walk_root) else {
            return never();
        };
        // The walk root's own config decides which directories are worth a closer look; the
        // look itself resolves the config of each directory.
        let base = match self.governing(&real_root) {
            Governing::Config(known) => real_root
                .strip_prefix(&known.root)
                .map(|prefix| (known, prefix.to_path_buf())),
            Governing::Defaults => return self.defaults_walk(walk_root),
            Governing::Unknown => return never(),
        };
        let Ok((known, prefix)) = base else {
            return never();
        };
        let pruner = self.clone();
        WalkPruner(Arc::new(move |dir| {
            let Some(rel) = below(&walk_root, dir) else {
                return false;
            };
            known.config.prunes_dir(&prefix.join(&rel)) && pruner.safe_to_prune(dir, &rel)
        }))
    }

    fn defaults_walk(&self, walk_root: PathBuf) -> WalkPruner {
        let pruner = self.clone();
        WalkPruner(Arc::new(move |dir| {
            let Some(rel) = below(&walk_root, dir) else {
                return false;
            };
            prunes(defaults(), &[], &rel) && pruner.safe_to_prune(dir, &rel)
        }))
    }
}

/// Whether `dir` holds a 2.x config: a `.slopvac.toml`, or a `pyproject.toml` that mentions
/// `slopvac` (or that cannot be read). Discovery refuses such a directory.
fn holds_legacy_config(dir: &Path) -> bool {
    dir.join(".slopvac.toml").is_file() || pyproject_mentions_slopvac(&dir.join("pyproject.toml"))
}

fn pyproject_mentions_slopvac(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    fs::read_to_string(path).map_or(true, |text| text.contains("slopvac"))
}

/// Whether the entry `name` at `path` can change which config governs the files beside and
/// below it: a `slopvac.toml`, a 2.x config, or, when `boundary` is set, a `.git`.
fn is_governance_marker(name: &str, path: &Path, boundary: bool) -> bool {
    name == FILE_NAME
        || name == ".slopvac.toml"
        || (boundary && name == ".git")
        || (name == "pyproject.toml" && pyproject_mentions_slopvac(path))
}

/// Whether anything strictly below `dir` could change which config governs a file there. The
/// entries of `dir` itself are its own markers, which the governing config already accounts
/// for. A directory that cannot be read holds no document, so it counts as holding none.
fn holds_nested_boundary(dir: &Path, boundary: bool) -> bool {
    let mut stack = vec![(dir.to_path_buf(), true)];
    while let Some((current, top)) = stack.pop() {
        let Ok(entries) = fs::read_dir(&current) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !top && is_governance_marker(&name, &entry.path(), boundary) {
                return true;
            }
            let descend = name != ".git" && entry.file_type().is_ok_and(|t| t.is_dir());
            if descend {
                stack.push((entry.path(), false));
            }
        }
    }
    false
}

/// Whether one walk leaves a directory out instead of entering it. Built by
/// [`DirPruner::for_walk`].
#[derive(Clone)]
pub struct WalkPruner(Arc<dyn Fn(&Path) -> bool + Send + Sync>);

impl WalkPruner {
    /// Whether the walk leaves out `dir`, a directory below its root.
    #[must_use]
    pub fn prunes(&self, dir: &Path) -> bool {
        (self.0)(dir)
    }
}

/// `dir` relative to `walk_root`, or `None` for the root itself and a path outside it.
fn below(walk_root: &Path, dir: &Path) -> Option<PathBuf> {
    dir.strip_prefix(walk_root)
        .ok()
        .filter(|rel| !rel.as_os_str().is_empty())
        .map(Path::to_path_buf)
}

fn defaults() -> &'static Gitignore {
    static MATCHER: OnceLock<Gitignore> = OnceLock::new();
    MATCHER.get_or_init(|| {
        let mut builder = GitignoreBuilder::new("");
        for pattern in DEFAULT_EXCLUDE {
            // The list is fixed and its globs compile; a failure would only drop one entry.
            let _ = builder.add_line(None, pattern);
        }
        builder.build().unwrap_or_else(|_| Gitignore::empty())
    })
}

/// A pattern as the gitignore matcher reads it: trailing whitespace is trimmed unless the last
/// space is escaped. Prefix analysis must read this form, not the text as written.
pub(crate) fn normalized(pattern: &str) -> &str {
    if pattern.ends_with("\\ ") {
        pattern
    } else {
        pattern.trim_end()
    }
}

/// Whether `exclude` covers everything inside `rel` and no `!` pattern could re-include a path
/// beneath it. Everything inside is covered when a pattern matches the directory itself, or a
/// directory-wide pattern (`**/name/**`, `dir/**`) matches a probe child. A pattern that matches
/// the probe alone (`**/*.md`) covers only some files, so it prunes nothing.
pub(crate) fn prunes(exclude: &Gitignore, reincludes: &[String], rel: &Path) -> bool {
    if reincludes.iter().any(|p| may_reinclude(p, rel)) {
        return false;
    }
    if exclude.matched_path_or_any_parents(rel, true).is_ignore() {
        return true;
    }
    match exclude.matched_path_or_any_parents(rel.join(PROBE), false) {
        ignore::Match::Ignore(glob) => glob.original().ends_with("/**"),
        _ => false,
    }
}

/// Whether the `!` pattern could match a path at or beneath the directory `dir`. It errs toward
/// yes: only a literal path prefix that parts from `dir` rules a pattern out.
fn may_reinclude(pattern: &str, dir: &Path) -> bool {
    let body = normalized(pattern);
    let body = body.strip_prefix('!').unwrap_or(body);
    let anchored = body.starts_with('/');
    let body = body.trim_start_matches('/').trim_end_matches('/');
    if !anchored && !body.contains('/') {
        return true;
    }
    let literal = body
        .split('/')
        .take_while(|s| !s.contains(['*', '?', '[', '{', '\\']));
    literal
        .zip(dir.components())
        .all(|(segment, part)| part.as_os_str().to_string_lossy() == segment)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    /// The prefix analysis reads the pattern as the matcher does: trailing whitespace is
    /// trimmed, so `keep ` names `keep`.
    #[rstest]
    #[case::a_space("!drafts/keep ", "drafts/keep/sub", true)]
    #[case::two_spaces("!drafts/keep  ", "drafts/keep/sub", true)]
    #[case::a_tab("!drafts/keep\t", "drafts/keep/sub", true)]
    #[case::trimmed("!drafts/keep", "drafts/keep/sub", true)]
    #[case::another_directory("!drafts/keep ", "drafts/other", false)]
    fn a_reinclude_is_read_after_the_matcher_trims_it(
        #[case] pattern: &str,
        #[case] dir: &str,
        #[case] reaches: bool,
    ) {
        assert_eq!(may_reinclude(pattern, Path::new(dir)), reaches);
    }
}
