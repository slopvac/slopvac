//! The directories a walk leaves out instead of entering: those that the effective `exclude`
//! covers, when no re-include (`!`) pattern could match a path beneath them.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use ignore::gitignore::{Gitignore, GitignoreBuilder};

use crate::load::LoadedConfig;
use crate::schema::DEFAULT_EXCLUDE;

/// A name no real file carries, probed as a child of a directory to ask whether `exclude`
/// covers everything inside it. The default entries are `**/<name>/**`, which match a path
/// inside the directory and not the directory itself.
const PROBE: &str = "\u{1}slopvac-prune-probe";

/// The pruning of directory walks under one config, or under the built-in `exclude` list when
/// no config governs. [`DirPruner::for_walk`] binds it to the root of one walk.
///
/// The rule: a directory is pruned when the effective `exclude` covers it and no `!` pattern
/// could match a path beneath it. A `!` pattern could match when it has no literal path prefix
/// (`!*.md`, `!**/keep`), names a file at any depth (`!keep.md`), or its literal prefix
/// (`!target/keep/**` has `target/keep`) lies on the directory's path. In those cases the walk
/// enters the directory and the exclusion filters its files afterwards.
#[derive(Clone)]
pub struct DirPruner(Option<Arc<LoadedConfig>>);

impl fmt::Debug for DirPruner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DirPruner")
    }
}

impl DirPruner {
    /// The pruner for walks that `config` governs, or that the built-in list governs when there
    /// is none.
    #[must_use]
    pub const fn new(config: Option<Arc<LoadedConfig>>) -> Self {
        Self(config)
    }

    /// The pruner of one walk of `walk_root`, spelled as the walker is given it: the paths the
    /// walk yields start with it. The root itself is never pruned.
    #[must_use]
    pub fn for_walk(&self, walk_root: &Path) -> WalkPruner {
        let walk_root: PathBuf = walk_root.to_path_buf();
        let Some(config) = self.0.clone() else {
            return WalkPruner(Arc::new(move |dir| {
                below(&walk_root, dir).is_some_and(|rel| prunes(defaults(), &[], &rel))
            }));
        };
        // The config root may spell the walk root otherwise (`.`, a link): place the walk root
        // under it once, by real paths. A root that is not under it prunes nothing.
        let prefix = fs::canonicalize(&walk_root).ok().and_then(|real| {
            let base = fs::canonicalize(&config.root).ok()?;
            real.strip_prefix(base).ok().map(Path::to_path_buf)
        });
        WalkPruner(Arc::new(move |dir| {
            prefix.as_ref().is_some_and(|prefix| {
                below(&walk_root, dir).is_some_and(|rel| config.prunes_dir(&prefix.join(rel)))
            })
        }))
    }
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
    let body = pattern.strip_prefix('!').unwrap_or(pattern);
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
