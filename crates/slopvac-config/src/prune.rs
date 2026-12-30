//! Which directories a directory walk opens: the built-in `exclude` list as a walk reads it.
//!
//! A directory that a `**/<name>/**` entry of the built-in list names is left out of a walk
//! without being opened, unless the config that governs its parent re-includes it. The walk
//! must decide before the directory is read, so a directory it leaves out costs no read.
//! `docs/contract/config.md`, section 4, sets the rule.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use ignore::gitignore::GitignoreBuilder;
use ignore::{DirEntry, WalkBuilder, WalkState};
use slopvac_fs::{VCS_DIRS, walk_admits};

use crate::discover::Discovery;
use crate::load::LoadedConfig;
use crate::presets::{PluginFile, Presets};
use crate::schema::DEFAULT_EXCLUDE;
use crate::source::Setting;

/// The directories that the built-in `exclude` list names with a `**/<name>/**` entry.
fn built_in_dirs() -> impl Iterator<Item = &'static str> {
    DEFAULT_EXCLUDE.iter().filter_map(|entry| {
        entry
            .strip_prefix("**/")
            .and_then(|rest| rest.strip_suffix("/**"))
    })
}

/// Whether a directory walk leaves out a directory called `name` by default: a version-control
/// directory, which no config re-includes, or a directory of the built-in `exclude` list, which
/// a config can re-include.
#[must_use]
pub fn is_default_skipped(name: &str) -> bool {
    VCS_DIRS.contains(&name) || built_in_dirs().any(|d| d == name)
}

/// Whether `name` is a directory that a config can re-include.
fn is_built_in_dir(name: &OsStr) -> bool {
    let name = name.to_string_lossy();
    built_in_dirs().any(|d| d == name)
}

/// The presets of a walk: none. A walk reads the `exclude` list only, which no plugin supplies.
struct NoPresets;

impl Presets for NoPresets {
    fn style(&self, _name: &str) -> Option<Vec<Setting>> {
        None
    }

    fn genre_chain(&self, _name: &str) -> Vec<Vec<Setting>> {
        Vec::new()
    }

    fn plugin_config(&self, _name: &str) -> Option<PluginFile> {
        None
    }
}

/// What governs the walk below one directory.
#[derive(Clone)]
enum Governing {
    /// No config: the built-in list governs.
    BuiltIn,
    /// A config that fails to load, or a 2.x config: the walk enters every directory.
    Failed,
    Config(Arc<LoadedConfig>),
}

/// Decides, for a directory walk, which directories it opens.
pub struct WalkPruner {
    explicit: Option<Arc<LoadedConfig>>,
    /// What governs each parent directory the walk asked about.
    governing: Mutex<HashMap<PathBuf, Governing>>,
    /// What each config file found for a parent loaded to, so a config that governs many
    /// directories is loaded once per walk.
    configs: Mutex<HashMap<PathBuf, Governing>>,
}

impl std::fmt::Debug for WalkPruner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WalkPruner")
            .field("explicit", &self.explicit.is_some())
            .finish_non_exhaustive()
    }
}

impl Default for WalkPruner {
    fn default() -> Self {
        Self::new()
    }
}

impl WalkPruner {
    /// A pruner whose governing config is the nearest config of each directory.
    #[must_use]
    pub fn new() -> Self {
        Self {
            explicit: None,
            governing: Mutex::default(),
            configs: Mutex::default(),
        }
    }

    /// This pruner with `config` as the governing config of every directory, as `--config`
    /// makes it.
    #[must_use]
    pub fn with_config(mut self, config: Arc<LoadedConfig>) -> Self {
        self.explicit = Some(config);
        self
    }

    /// Whether a walk admits `entry`. The root, a file and a directory that is not on the
    /// default list are admitted as [`walk_admits`] decides. A directory on the built-in list
    /// is admitted only when the config that governs its parent re-includes it.
    #[must_use]
    pub fn admits(&self, entry: &DirEntry) -> bool {
        if !walk_admits(entry.depth(), entry.file_type(), entry.file_name()) {
            return false;
        }
        let is_dir = entry.file_type().is_some_and(|t| t.is_dir());
        entry.depth() == 0 || !is_dir || self.opens(entry.path())
    }

    /// Whether a walk opens the directory `dir`, met below the walk's own root: not a
    /// version-control directory, and, for a directory on the built-in list, one that the
    /// config that governs its parent re-includes.
    fn opens(&self, dir: &Path) -> bool {
        let Some(name) = dir.file_name() else {
            return true;
        };
        if VCS_DIRS.iter().any(|v| OsStr::new(v) == name) {
            return false;
        }
        if !is_built_in_dir(name) {
            return true;
        }
        dir.parent().is_none_or(|parent| self.enters(parent, name))
    }

    /// Whether the walk opens the built-in directory `name` below `parent`.
    fn enters(&self, parent: &Path, name: &OsStr) -> bool {
        match self.governing_of(parent) {
            Governing::BuiltIn => false,
            Governing::Failed => true,
            Governing::Config(config) => {
                let below = fs::canonicalize(parent)
                    .ok()
                    .and_then(|p| p.strip_prefix(&config.root).map(Path::to_path_buf).ok());
                reaches(
                    config.listed_exclude(),
                    below.as_deref().map(|p| p.join(name)).as_deref(),
                )
            }
        }
    }

    fn governing_of(&self, parent: &Path) -> Governing {
        if let Some(config) = &self.explicit {
            return Governing::Config(Arc::clone(config));
        }
        let key = fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf());
        if let Some(hit) = self
            .governing
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&key)
        {
            return hit.clone();
        }
        let found = self.governing_config(&key);
        self.governing
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key, found.clone());
        found
    }

    /// What governs a directory whose nearest config search starts at `dir`, a canonical path.
    /// The search for the config file runs once per directory; the load runs once per file.
    fn governing_config(&self, dir: &Path) -> Governing {
        let discovery = Discovery::new(&NoPresets);
        let path = match discovery.nearest_path(dir) {
            Ok(None) => return Governing::BuiltIn,
            Ok(Some(path)) => path,
            Err(_) => return Governing::Failed,
        };
        if let Some(hit) = self
            .configs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&path)
        {
            return hit.clone();
        }
        let found = match discovery.nearest(dir) {
            Ok(Some(config)) => Governing::Config(config),
            Ok(None) => Governing::BuiltIn,
            Err(_) => Governing::Failed,
        };
        self.configs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(path, found.clone());
        found
    }

    /// Walk what `builder` describes and hand each entry to `visit`, as the walk meets it,
    /// opening no directory that this pruner leaves out. The walk stops when `visit` returns
    /// [`WalkState::Quit`]. The `ignore` crate's serial walker opens a directory before it
    /// asks its filter, so this runs the walker on one worker thread, whose filter runs before
    /// the directory is read. The order of the entries is not defined.
    pub fn walk<F>(self: &Arc<Self>, mut builder: WalkBuilder, visit: F)
    where
        F: FnMut(Result<DirEntry, ignore::Error>) -> WalkState + Send,
    {
        let pruner = Arc::clone(self);
        builder.filter_entry(move |entry| pruner.admits(entry));
        builder.threads(1);
        let visit = Mutex::new(visit);
        builder.build_parallel().run(|| {
            let visit = &visit;
            Box::new(move |entry| (visit.lock().unwrap_or_else(PoisonError::into_inner))(entry))
        });
    }
}

/// Whether a walk governed by `config` opens the built-in directory at `dir`, a canonical path:
/// the config re-includes it, as [`WalkPruner`] decides for the directory below its parent. A
/// directory outside the root of `config` is reached by an unanchored pattern only.
#[must_use]
pub fn reincludes_dir(config: &LoadedConfig, dir: &Path) -> bool {
    reaches(config.listed_exclude(), dir.strip_prefix(&config.root).ok())
}

/// Whether a `!` pattern of `listed` could match a path beneath the directory `dir`, a path
/// relative to the config root, or `None` when the directory is outside the root.
///
/// The pruner reads each pattern as the matcher reads its line: trailing whitespace is trimmed
/// unless a backslash escapes it. A pattern could match when it names no directory (`!*.md`,
/// `!keep.md`, `!vendor/`), so it may match at any depth, or when its leading components agree
/// with the path of the directory. Whether the files below the directory stay excluded is the
/// matcher's business: this only decides that the walk must look, and it leaves a directory out
/// only on a mismatch that the matcher's own syntax proves.
fn reaches(listed: &[String], dir: Option<&Path>) -> bool {
    let dir: Option<Vec<String>> = dir.map(|p| {
        p.components()
            .filter_map(|c| match c {
                Component::Normal(n) => Some(n.to_string_lossy().into_owned()),
                _ => None,
            })
            .collect()
    });
    listed.iter().any(|pattern| {
        let line = if pattern.ends_with("\\ ") {
            pattern.as_str()
        } else {
            pattern.trim_end()
        };
        let Some(negated) = line.strip_prefix('!') else {
            return false;
        };
        let trimmed = negated.trim_end_matches('/');
        let anchored = negated.starts_with('/') || trimmed.contains('/');
        if !anchored {
            return true;
        }
        let Some(dir) = &dir else {
            return false;
        };
        let parts: Vec<&str> = trimmed.split('/').filter(|c| !c.is_empty()).collect();
        let shared = parts.len().min(dir.len());
        if parts[..shared].contains(&"**") {
            return true;
        }
        prefix_agrees(&parts[..shared], &dir[..shared]) && parts.len() >= dir.len()
    })
}

/// Whether the leading pattern components `parts` could match the leading directory names
/// `actual`, which are as many. They are compiled as one anchored directory line, so each
/// component keeps what the full matcher keeps inside a pattern: its whitespace, and a leading
/// `#` or `!` as a literal. A prefix that does not compile proves no mismatch, so it agrees.
fn prefix_agrees(parts: &[&str], actual: &[String]) -> bool {
    if parts.is_empty() {
        return true;
    }
    let line = format!("/{}/", parts.join("/"));
    let mut builder = GitignoreBuilder::new("");
    if builder.add_line(None, &line).is_err() {
        return true;
    }
    match builder.build() {
        Ok(matcher) => matcher.matched(actual.join("/"), true).is_ignore(),
        Err(_) => true,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
mod tests {
    use super::*;

    fn strings(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[rstest::rstest]
    #[case("!*.md", "vendor", true)]
    #[case("!**/keep", "vendor", true)]
    #[case("!keep.md", "vendor", true)]
    #[case("!vendor/", "pkg/vendor", true)]
    #[case("!target/keep/**", "target", true)]
    #[case("!target/keep/**", "pkg/target", false)]
    #[case("!/vendor/", "vendor", true)]
    #[case("!/vendor/", "pkg/vendor", false)]
    #[case("!docs/vendor/**", "docs/vendor", true)]
    #[case("!/docs", "docs/vendor", false)]
    #[case("!docs/*/**", "docs/vendor", true)]
    #[case("!docs/** ", "docs/vendor", true)]
    #[case("drafts/**", "vendor", false)]
    #[case("!#docs/vendor/", "#docs/vendor", true)]
    #[case("!docs/!vendor/", "docs/!vendor", true)]
    #[case("!docs /vendor/", "docs /vendor", true)]
    #[case("!docs /vendor/", "docs/vendor", false)]
    #[case("!docs\t/vendor/", "docs\t/vendor", true)]
    #[case("!/docs /vendor/", "docs /vendor", true)]
    fn a_negated_pattern_reaches_a_directory_by_its_literal_prefix(
        #[case] pattern: &str,
        #[case] dir: &str,
        #[case] expected: bool,
    ) {
        let got = reaches(&strings(&[pattern]), Some(Path::new(dir)));
        assert_eq!(got, expected, "{pattern} on {dir}");
    }

    #[test]
    fn a_directory_outside_the_root_is_reached_by_an_unanchored_pattern_only() {
        assert!(reaches(&strings(&["!vendor/"]), None));
        assert!(!reaches(&strings(&["!docs/vendor/"]), None));
    }

    #[test]
    fn the_default_skipped_names_are_the_version_control_and_built_in_directories() {
        for name in [
            ".git",
            ".jj",
            "node_modules",
            "apm_modules",
            "venv",
            "vendor",
            "target",
        ] {
            assert!(is_default_skipped(name), "{name}");
        }
        assert!(!is_default_skipped("docs"));
    }
}
