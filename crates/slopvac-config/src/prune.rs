//! The directories a walk leaves out instead of entering: the built-in default directories of
//! `exclude` (`node_modules`, `target` and the rest), while the config that governs the walk
//! where it meets one still lists that entry.
//!
//! The rule keeps the walk that 2.x and the hard-coded skip list gave, and makes the list a
//! setting:
//!
//! 1. Only a default directory entry, `**/<name>/**`, prunes. The walk leaves out a directory
//!    called `<name>` when the effective `exclude` of the config that governs its parent still
//!    lists that entry as written, and no `!` pattern of that list could match a path beneath it.
//!    When no config governs, the built-in list applies and the directory is left out. The walk
//!    never opens such a directory, so a `slopvac.toml` or `.git` inside it is not reached.
//! 2. A pattern the user adds never prunes: the walk enters the directory, and each file meets
//!    the `exclude` of its own nearest config, so a child config can re-include its files.
//! 3. A config that drops the entry from its `exclude`, sets `exclude = []`, or adds a `!`
//!    pattern that could reach beneath the directory makes the walk enter it.
//! 4. A config that fails to load, or a 2.x config, prunes nothing. The run reports it.
//!
//! The version-control directories are not part of this rule: [`slopvac_fs::walk_admits`]
//! refuses them in every walk.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use crate::load::LoadedConfig;
use crate::schema::DEFAULT_EXCLUDE;

/// What governs the files of one directory: the config they find, as
/// [`Discovery::nearest`](crate::Discovery::nearest) finds it, or the `--config` file.
#[derive(Clone)]
pub enum Governing {
    /// A config that loaded.
    Config(Arc<LoadedConfig>),
    /// No config: the built-in list.
    Defaults,
    /// A config that failed to load, or a 2.x config. Nothing below it is pruned.
    Unknown,
}

impl Governing {
    /// What a config lookup found: a config, none, or a failure.
    #[must_use]
    pub fn of<E>(found: Result<Option<Arc<LoadedConfig>>, E>) -> Self {
        match found {
            Ok(Some(config)) => Self::Config(config),
            Ok(None) => Self::Defaults,
            Err(_) => Self::Unknown,
        }
    }
}

/// The pruning of one directory walk. The walk calls [`WalkPruner::entered`] for each directory
/// it yields, before it lists that directory, and filters each entry with
/// [`WalkPruner::admits`]. `lint` and `validate` both walk this way.
#[derive(Clone, Default)]
pub struct WalkPruner {
    /// What governs the files of each directory the walk entered, by the path the walk gave it.
    entered: Arc<Mutex<HashMap<PathBuf, Governing>>>,
}

impl std::fmt::Debug for WalkPruner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WalkPruner")
    }
}

impl WalkPruner {
    /// A pruner for one walk.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Record that the walk yielded `entry`. For a directory, `governs` names what governs the
    /// files in it, which decides whether its children are pruned.
    pub fn entered(&self, entry: &ignore::DirEntry, governs: &dyn Fn(&Path) -> Governing) {
        if !entry.file_type().is_some_and(|t| t.is_dir()) {
            return;
        }
        let dir = entry.path();
        slopvac_fs::note_open(dir);
        let governing = governs(dir);
        self.entered
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(dir.to_path_buf(), governing);
    }

    /// Whether the walk admits `entry`: [`slopvac_fs::walk_admits`], and not a directory that
    /// [`prunes`] leaves out under what governs its parent.
    #[must_use]
    pub fn admits(&self, entry: &ignore::DirEntry) -> bool {
        if !slopvac_fs::walk_admits(entry.depth(), entry.file_type(), entry.file_name()) {
            return false;
        }
        if entry.depth() == 0 || !entry.file_type().is_some_and(|t| t.is_dir()) {
            return true;
        }
        let dir = entry.path();
        let Some(parent) = dir.parent() else {
            return true;
        };
        let governing = self
            .entered
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(parent)
            .cloned();
        // A parent the walk did not report governs nothing known: enter.
        !governing.is_some_and(|g| prunes(&g, dir))
    }
}

/// Whether a walk leaves out the directory `dir`, whose parent's files `governing` governs. This
/// is the one decision both `lint` and `validate` make; see the module documentation.
#[must_use]
pub fn prunes(governing: &Governing, dir: &Path) -> bool {
    let Some(entry) = dir
        .file_name()
        .and_then(|name| default_entry(&name.to_string_lossy()))
    else {
        return false;
    };
    match governing {
        Governing::Defaults => true,
        Governing::Unknown => false,
        Governing::Config(config) => fs::canonicalize(dir)
            .ok()
            .and_then(|real| real.strip_prefix(&config.root).ok().map(Path::to_path_buf))
            .is_some_and(|rel| config.prunes_default_dir(entry, &rel)),
    }
}

/// The default `exclude` entry, `**/<name>/**`, that names a directory called `name`.
pub(crate) fn default_entry(name: &str) -> Option<&'static str> {
    DEFAULT_EXCLUDE.iter().copied().find(|entry| {
        entry
            .strip_prefix("**/")
            .and_then(|e| e.strip_suffix("/**"))
            .is_some_and(|n| n == name)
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

/// Whether the `!` pattern could match a path at or beneath the directory `dir`. It errs toward
/// yes: only a literal path prefix that parts from `dir` rules a pattern out.
pub(crate) fn may_reinclude(pattern: &str, dir: &Path) -> bool {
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

    /// Only the directory entries of the default list name a prunable directory: not the
    /// `CHANGELOG.md` file entry, not `.git` (the walk refuses it anyway), not another name.
    #[rstest]
    #[case::node_modules("node_modules", Some("**/node_modules/**"))]
    #[case::target("target", Some("**/target/**"))]
    #[case::pycache("__pycache__", Some("**/__pycache__/**"))]
    #[case::changelog("CHANGELOG.md", None)]
    #[case::docs("docs", None)]
    #[case::a_prefix("target2", None)]
    fn a_default_directory_is_named_by_its_entry(#[case] name: &str, #[case] entry: Option<&str>) {
        assert_eq!(default_entry(name), entry);
    }

    #[test]
    fn no_config_prunes_every_default_directory_and_an_unknown_one_prunes_none() {
        let dir = Path::new("a/node_modules");
        assert!(prunes(&Governing::Defaults, dir));
        assert!(!prunes(&Governing::Unknown, dir));
        assert!(!prunes(&Governing::Defaults, Path::new("a/docs")));
    }
}
