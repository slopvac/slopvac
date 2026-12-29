//! File discovery: turn command-line targets into the ordered list of files to lint.
//!
//! Targets are files, directories or glob patterns. Directory walks use the
//! `ignore` crate and glob targets use `globset`. Output order is deterministic:
//! targets in the order given, and inside a directory the files sorted by name
//! before the sub-directories, each sorted by name.
//!
//! Rules carried over from the 2.x reference (`_expand_paths` in `pipeline.py`):
//!
//! - Directory walks skip the version-control directories and the directories of the default
//!   `exclude` list below the target, without opening them, unless the config that governs
//!   the parent re-includes one. Hidden directories are walked, and symlinks met during a walk are never followed or listed.
//! - A symlink named *as a target* is accepted (2.x #253): only symlinks found by
//!   walking are rejected.
//! - Names match case-insensitively through the [`FileKind`] registry.
//! - A target that is not selected is never dropped silently: it is recorded in
//!   [`Discovery::skipped`] (explicit files) or [`Discovery::notes`] (unsupported
//!   source files met in a comment-mode walk).
//!
//! `.gitignore` handling is off unless [`Options::use_gitignore`] is set, and it
//! applies to directory walks only: a file named explicitly is always linted.
//! Inside a git repository (the nearest ancestor with a `.git` directory or file)
//! the `.gitignore` files from the repository root down and `.git/info/exclude`
//! apply to a nested target; nothing above the root does, and `core.excludesFile`
//! is not read. Outside a repository only `.gitignore` files in the target and
//! below apply.
//!
//! [`Options::binary`] adds binary containers to a prose selection. A walk selects the
//! names that give a listed format alone (`slopvac_extract::is_binary_name`): the Office
//! Open XML and `OpenDocument` suffixes, `.drawio.png` and `.excalidraw.png`. An explicit
//! file or a glob match also selects a bare `.png`, an `.epub` and a `.pdf`, so that the
//! linter can read the PNG's embedded source or report the format it does not read.
//!
//! [`Options::excludes`] applies config `exclude` patterns to every collected
//! file, explicit ones included; an excluded explicit file lands in
//! [`Discovery::skipped`].

mod exclude;
mod kind;
mod syntax;

use std::collections::hash_map::Entry;
use std::collections::{BTreeSet, HashMap};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use globset::GlobBuilder;
use ignore::{WalkBuilder, WalkState};
use slopvac_config::WalkPruner;

pub use exclude::{ExcludeError, Excludes};
pub use kind::FileKind;
pub use syntax::resolve_target;

/// Which kinds of file a run selects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Selection {
    /// Prose documents only (Markdown, MDX, HTML, RST, plain text).
    #[default]
    Prose,
    /// Comments in source and TOML files only.
    CodeComments,
    /// Every file that either of the above lists, for callers that decide per file.
    Both,
}

/// Discovery settings supplied by the caller.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct Options {
    /// Which file kinds to select.
    pub selection: Selection,
    /// Honour `.gitignore` files while walking directories.
    pub use_gitignore: bool,
    /// Config `exclude` patterns. They apply to every collected file, named
    /// explicitly or found by a walk or glob, as `Config.is_excluded` did in 2.x.
    /// An excluded explicit file is reported in [`Discovery::skipped`].
    pub excludes: Option<Excludes>,
    /// Select binary containers as [`FileKind::Binary`] beside the prose kinds. Off by
    /// default. A code-comments selection ignores it.
    pub binary: bool,
    /// The suffixes that `[hooks.extractors]` maps to an extractor hook, lower-case. A file
    /// whose name ends with one is selected as [`FileKind::Extracted`], named or walked, after
    /// the built-in kinds, which a mapped key never shares a suffix with. A code-comments
    /// selection ignores it.
    pub extracted: Vec<String>,
    /// Select every file that no built-in or binary kind takes as [`FileKind::Extracted`],
    /// whatever its suffix, for a caller that keeps only the files whose own config maps their
    /// suffix (config.md, section 1.3.4). A code-comments selection ignores it. Discovery then
    /// leaves the names of one file unmerged, for the caller to merge after its selection.
    pub extracted_any: bool,
    /// Decides which built-in directories a walk opens. `None` reads the nearest config of
    /// each directory.
    pruner: Option<Arc<WalkPruner>>,
}

impl Options {
    /// The same options with `pruner` deciding which built-in directories a walk opens, as
    /// `--config` makes one config govern every directory.
    #[must_use]
    pub fn with_pruner(mut self, pruner: WalkPruner) -> Self {
        self.pruner = Some(Arc::new(pruner));
        self
    }

    fn pruner(&self) -> Arc<WalkPruner> {
        self.pruner
            .clone()
            .unwrap_or_else(|| Arc::new(WalkPruner::new()))
    }

    /// The same options with another selection.
    #[must_use]
    pub fn with_selection(mut self, selection: Selection) -> Self {
        self.selection = selection;
        self
    }

    /// The same options with `.gitignore` handling on or off.
    #[must_use]
    pub fn with_use_gitignore(mut self, use_gitignore: bool) -> Self {
        self.use_gitignore = use_gitignore;
        self
    }

    /// The same options with config `exclude` patterns.
    #[must_use]
    pub fn with_excludes(mut self, excludes: Option<Excludes>) -> Self {
        self.excludes = excludes;
        self
    }

    /// The same options with binary containers selected or not.
    #[must_use]
    pub const fn with_binary(mut self, binary: bool) -> Self {
        self.binary = binary;
        self
    }

    /// The same options with the suffixes of the mapped extractor hooks.
    #[must_use]
    pub fn with_extracted(mut self, suffixes: Vec<String>) -> Self {
        self.extracted = suffixes;
        self
    }

    /// The same options with every file that no other kind takes selected as
    /// [`FileKind::Extracted`], or not.
    #[must_use]
    pub const fn with_extracted_any(mut self, any: bool) -> Self {
        self.extracted_any = any;
        self
    }

    /// The kind that a file named `name` takes under these options, or `None` when they do not
    /// select it: `named` for a file that a target or a glob match names, else a walked one.
    /// A caller that discovers under [`Selection::Both`] classifies each listing again under
    /// the selection of the listing's own config, so it keeps a listing exactly when discovery
    /// under that selection would list it. [`Options::check_named`] refuses a named file that
    /// a code-comments selection does not read.
    #[must_use]
    pub fn kind_of(&self, name: &str, named: bool) -> Option<FileKind> {
        if !named && self.selection == Selection::Prose && is_config_name(name) {
            return None;
        }
        let binary = if named {
            FileKind::named_binary(name)
        } else {
            FileKind::walked_binary(name)
        };
        select(name, self.selection)
            .or_else(|| binary.filter(|_| self.selects_binary()))
            .or_else(|| self.mapped(name))
    }

    /// Refuse the named file `path` when the selection is code comments and its name is no
    /// source language that a code-comments run reads.
    ///
    /// # Errors
    /// [`DiscoverError::UnsupportedSource`], which names the supported extensions.
    pub fn check_named(&self, path: &Path) -> Result<(), DiscoverError> {
        let name = file_name(path);
        if self.selection == Selection::CodeComments && FileKind::comment(&name).is_none() {
            return Err(DiscoverError::UnsupportedSource {
                path: path.to_path_buf(),
                message: unsupported_message(&name),
            });
        }
        Ok(())
    }

    /// The mapped-suffix kind of `name`, unless the selection is code comments.
    fn mapped(&self, name: &str) -> Option<FileKind> {
        if self.selection == Selection::CodeComments {
            return None;
        }
        if self.extracted_any {
            return Some(FileKind::Extracted);
        }
        FileKind::mapped(name, &self.extracted)
    }

    /// Whether binary containers are selected: asked for, and the selection has prose.
    fn selects_binary(&self) -> bool {
        self.binary && self.selection != Selection::CodeComments
    }
}

/// A file chosen for linting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredFile {
    /// Path as built from the target, not canonicalised.
    pub path: PathBuf,
    /// What the file holds.
    pub kind: FileKind,
    /// Whether the user named the file, as a target or through a glob, rather than a
    /// directory walk finding it. A named file in a format no extractor reads is an error; a
    /// walked one is passed over (plugin-protocol.md section 5.5.1).
    pub named: bool,
}

impl DiscoveredFile {
    /// Fold `other`, another listing of the same file, into this one. The file counts as named
    /// when either listing named it. A named binary listing gives its kind and path, the name
    /// that format detection reads, over any other listing, so a named `flow.drawio.png` link
    /// to a walked `blob.md` reads as the diagram whichever listing came first. Otherwise this
    /// listing keeps its kind and path.
    pub fn merge(&mut self, other: Self) {
        let named = self.named || other.named;
        if other.outranks(self) {
            *self = other;
        }
        self.named = named;
    }

    /// Whether this listing's kind and path win over `other`'s: a named listing over a walked
    /// one, then a binary kind over a text kind. Two text listings keep the first, as before
    /// binary containers were selected.
    fn outranks(&self, other: &Self) -> bool {
        let binary = |f: &Self| f.kind == FileKind::Binary;
        (binary(self) || binary(other)) && (self.named, binary(self)) > (other.named, binary(other))
    }
}

/// A target that was asked for and not linted, with the reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skipped {
    /// The skipped path.
    pub path: PathBuf,
    /// Why it was skipped.
    pub reason: String,
}

/// The result of [`discover`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Discovery {
    /// Files to lint, in deterministic order, without duplicates, unless
    /// [`Options::extracted_any`] leaves the names of one file for the caller to merge.
    pub files: Vec<DiscoveredFile>,
    /// Explicit files that no selected kind covers.
    pub skipped: Vec<Skipped>,
    /// Each target that was walked as a directory, by the path walked, in target order.
    pub directories: Vec<PathBuf>,
    /// Informational notes; they do not change the exit status.
    pub notes: Vec<String>,
}

/// Why discovery failed.
#[derive(Debug, thiserror::Error)]
pub enum DiscoverError {
    /// A target is not a file, a directory or a pattern with a match.
    #[error("{}", crate::messages::discover_missing(.0))]
    NoSuchTarget(String),
    /// An explicit file is not a supported source language in comment mode.
    #[error("{}", crate::messages::unsupported_source(.path, .message))]
    UnsupportedSource {
        /// The offending file.
        path: PathBuf,
        /// What is unsupported and what is supported.
        message: String,
    },
    /// A glob target holds more brace alternatives than discovery will expand.
    #[error("{}", crate::messages::glob_limit(.pattern, *.limit))]
    TooManyAlternatives {
        /// The pattern as given.
        pattern: String,
        /// The expansion cap.
        limit: usize,
    },
    /// A glob target does not parse.
    #[error("{}", crate::messages::glob_invalid(.pattern, .source))]
    InvalidGlob {
        /// The pattern as given.
        pattern: String,
        /// The parse error.
        source: globset::Error,
    },
    /// The directory walk hit an I/O error.
    #[error("{}", crate::messages::walk_error(.path, .source))]
    Walk {
        /// The walk root.
        path: PathBuf,
        /// The underlying error.
        source: ignore::Error,
    },
}

/// Expand `targets` into the files to lint.
#[allow(
    clippy::needless_pass_by_value,
    reason = "callers build `Options` inline"
)]
pub fn discover<S: AsRef<str>>(
    targets: &[S],
    options: Options,
) -> Result<Discovery, DiscoverError> {
    let mut out = Discovery::default();

    for target in targets {
        let target = target.as_ref();
        let cleaned = syntax::resolve_target(Path::new(target));
        let path = cleaned.as_path();
        if path.is_dir() {
            walk_dir(path, &options, &mut out)?;
            out.directories.push(cleaned);
        } else if path.is_file() {
            explicit(path, &options, &mut out)?;
        } else {
            for matched in expand_glob(target)? {
                explicit(&matched, &options, &mut out)?;
            }
        }
    }

    // A caller that selects mapped suffixes itself merges the listings after its selection,
    // so the name that a config maps is the one that survives.
    if options.extracted_any {
        return Ok(out);
    }
    // The first listing of a file keeps its place. The listings merge into one
    // (`DiscoveredFile::merge`), whatever their order.
    let mut first: HashMap<PathBuf, usize> = HashMap::new();
    let mut files: Vec<DiscoveredFile> = Vec::with_capacity(out.files.len());
    for file in std::mem::take(&mut out.files) {
        let key = std::fs::canonicalize(&file.path).unwrap_or_else(|_| file.path.clone());
        match first.entry(key) {
            Entry::Occupied(at) => files[*at.get()].merge(file),
            Entry::Vacant(slot) => {
                slot.insert(files.len());
                files.push(file);
            }
        }
    }
    out.files = files;
    Ok(out)
}

/// The reason that [`Discovery::skipped`] gives for a named file that `exclude` covers, for a
/// caller that applies the exclusion itself.
#[must_use]
pub fn excluded_reason() -> String {
    crate::messages::EnginePhrase::DiscoverExcluded.text()
}

/// The reason that [`Discovery::skipped`] gives for a named file that no selected kind covers,
/// for a caller that selects mapped suffixes itself ([`Options::extracted_any`]).
#[must_use]
pub fn kind_skipped_reason() -> String {
    crate::messages::EnginePhrase::DiscoverKindSkipped.text()
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map_or_default(|n| n.to_string_lossy().into_owned())
}

/// The kind a file has under `selection`, or `None` when it is not selected.
fn select(name: &str, selection: Selection) -> Option<FileKind> {
    match selection {
        Selection::Prose => FileKind::prose(name),
        Selection::CodeComments => FileKind::comment(name),
        Selection::Both => FileKind::from_file_name(name),
    }
}

fn is_excluded(options: &Options, path: &Path) -> bool {
    options
        .excludes
        .as_ref()
        .is_some_and(|e| e.is_excluded(path))
}

/// Whether `name` is the file name of a slopvac config, which a prose walk never lists.
fn is_config_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower == "slopvac.toml" || lower == ".slopvac.toml"
}

fn explicit(path: &Path, options: &Options, out: &mut Discovery) -> Result<(), DiscoverError> {
    options.check_named(path)?;
    let name = file_name(path);
    if is_excluded(options, path) {
        out.skipped.push(Skipped {
            path: path.to_path_buf(),
            reason: crate::messages::EnginePhrase::DiscoverExcluded.text(),
        });
        return Ok(());
    }
    match options.kind_of(&name, true) {
        Some(kind) => out.files.push(DiscoveredFile {
            path: path.to_path_buf(),
            kind,
            named: true,
        }),
        None => out.skipped.push(Skipped {
            path: path.to_path_buf(),
            reason: crate::messages::EnginePhrase::DiscoverKindSkipped.text(),
        }),
    }
    Ok(())
}

fn unsupported_message(name: &str) -> String {
    let lower = name.to_lowercase();
    let shown = match lower.rfind('.').filter(|&i| i > 0) {
        Some(i) => lower[i..].to_owned(),
        None if lower.is_empty() => "<extensionless>".to_owned(),
        None => lower,
    };
    crate::messages::EngineDetails::DiscoverUnsupported {
        path: shown,
        extensions: kind::supported_extensions(),
    }
    .to_string()
}

fn walk_dir(root: &Path, options: &Options, out: &mut Discovery) -> Result<(), DiscoverError> {
    let mut builder = WalkBuilder::new(root);
    builder
        .standard_filters(false)
        .hidden(false)
        .follow_links(false);
    configure_gitignore(&mut builder, root, options.use_gitignore);
    let mut files: Vec<PathBuf> = Vec::new();
    let mut failure = None;
    options.pruner().walk(builder, |entry| match entry {
        Ok(entry) => {
            if entry.file_type().is_some_and(|t| t.is_file()) {
                files.push(entry.into_path());
            }
            WalkState::Continue
        }
        Err(source) => {
            failure = Some(source);
            WalkState::Quit
        }
    });
    if let Some(source) = failure {
        return Err(DiscoverError::Walk {
            path: root.to_path_buf(),
            source,
        });
    }
    // Files of a directory come before its sub-directories, as in the 2.x walk.
    files.sort_by_key(|path| walk_order(path));

    for path in files {
        let name = file_name(&path);
        if is_excluded(options, &path) {
            continue;
        }
        let kind = options.kind_of(&name, false);
        if let Some(kind) = kind {
            out.files.push(DiscoveredFile {
                path,
                kind,
                named: false,
            });
        } else if options.selection != Selection::Prose && FileKind::prose(&name).is_none() {
            out.notes.push(
                crate::messages::EngineDetails::DiscoverSkipped {
                    path: path.display().to_string(),
                    extensions: unsupported_message(&name),
                }
                .to_string(),
            );
        }
    }
    Ok(())
}

/// Nearest ancestor of `target` (or `target` itself) holding a `.git` entry. A
/// `.git` file counts, as in worktrees and submodules.
fn repository_root(target: &Path) -> Option<PathBuf> {
    let absolute = std::fs::canonicalize(target)
        .or_else(|_| std::path::absolute(target))
        .ok()?;
    absolute
        .ancestors()
        .find(|dir| dir.join(".git").exists())
        .map(Path::to_path_buf)
}

/// Inside a repository: `.gitignore` files from the repository root down, plus
/// `.git/info/exclude`; nothing above the root. `core.excludesFile` is left out
/// because it depends on the user's machine. Outside a repository: only
/// `.gitignore` files in the target and below.
fn configure_gitignore(builder: &mut WalkBuilder, target: &Path, enabled: bool) {
    let in_repo = enabled && repository_root(target).is_some();
    builder
        .git_ignore(enabled)
        .git_exclude(in_repo)
        .parents(in_repo)
        .require_git(in_repo);
}

/// Sort key giving 2.x `os.walk` order: at each level, files by name, then
/// directories by name, depth first.
fn walk_order(path: &Path) -> Vec<(bool, std::ffi::OsString)> {
    let parts: Vec<_> = path.components().collect();
    let last = parts.len().saturating_sub(1);
    parts
        .iter()
        .enumerate()
        .map(|(i, c)| (i != last, c.as_os_str().to_owned()))
        .collect()
}

/// The most brace alternatives one glob target may expand to.
const MAX_ALTERNATIVES: usize = 1024;

/// Match a non-existent target as a glob, relative to the working directory or
/// absolute. Only files match; results are sorted and unique.
///
/// Brace groups are expanded into brace-free patterns first, so each one gets its
/// own depth bound and directory pruning.
fn expand_glob(pattern: &str) -> Result<Vec<PathBuf>, DiscoverError> {
    // `./docs/*.md` and `docs/*.md` are the same pattern; candidates below are
    // normalised the same way.
    let normalised: PathBuf = Path::new(pattern)
        .components()
        .filter(|c| *c != Component::CurDir)
        .collect();
    let normalised = normalised.to_string_lossy();
    let alternatives =
        syntax::expand_braces(&normalised, MAX_ALTERNATIVES, syntax::BACKSLASH_ESCAPES)
            .ok_or_else(|| DiscoverError::TooManyAlternatives {
                pattern: pattern.to_owned(),
                limit: MAX_ALTERNATIVES,
            })?;
    let mut matches = BTreeSet::new();
    for alternative in &alternatives {
        matches.extend(glob_files(alternative, pattern)?);
    }
    if matches.is_empty() {
        return Err(DiscoverError::NoSuchTarget(pattern.to_owned()));
    }
    Ok(matches.into_iter().collect())
}

/// Files matching one brace-free `pattern`. `target` is the pattern as typed.
fn glob_files(pattern: &str, target: &str) -> Result<Vec<PathBuf>, DiscoverError> {
    let invalid = |source| DiscoverError::InvalidGlob {
        pattern: target.to_owned(),
        source,
    };
    let compile = |text: &str| {
        GlobBuilder::new(text)
            .literal_separator(true)
            .build()
            .map(|g| g.compile_matcher())
            .map_err(invalid)
    };
    compile(pattern)?; // reject a malformed pattern before touching the disk

    // Walk from the longest leading run of components without glob syntax. The
    // last component is never part of it: it names what to match.
    let mut base = PathBuf::new();
    let components: Vec<_> = Path::new(pattern).components().collect();
    for component in &components[..components.len().saturating_sub(1)] {
        let text = component.as_os_str().to_string_lossy();
        if text.contains(['*', '?', '[', '{']) {
            break;
        }
        base.push(component);
    }
    let base_len = base.components().count();
    // Resolve the base once, as a direct target would be, so every match is
    // emitted under the resolved directory (`link/..` is the link target's parent).
    let base = syntax::resolve_target(&base);
    if !base.is_dir() {
        return Ok(Vec::new());
    }

    // Bound the walk by the pattern: no recursion without `**`, and directories
    // that cannot match their component are never read.
    let rest: Vec<String> = Path::new(pattern)
        .components()
        .skip(base_len)
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    // Components before the first `**` each fix one directory level; from `**`
    // on, any depth can match and nothing is pruned.
    let first_recursive = rest.iter().position(|c| c.contains("**"));
    let prefix = rest[..first_recursive.unwrap_or(rest.len())]
        .iter()
        .map(|c| compile(c))
        .collect::<Result<Vec<_>, _>>()?;
    let recursive = first_recursive.is_some();
    // Matching uses the part below the base, so the resolved base needs no escaping.
    let below = compile(&rest.join("/"))?;
    let mut builder = WalkBuilder::new(&base);
    builder
        .standard_filters(false)
        .hidden(false)
        .follow_links(false)
        .max_depth((!recursive).then_some(rest.len()))
        .filter_entry(move |entry| {
            let is_dir = entry.file_type().is_some_and(|t| t.is_dir());
            match entry.depth().checked_sub(1).and_then(|d| prefix.get(d)) {
                Some(component) if is_dir => component.is_match(entry.file_name()),
                _ => true,
            }
        });
    let mut matches = Vec::new();
    for entry in builder.build() {
        let entry = entry.map_err(|source| DiscoverError::Walk {
            path: base.clone(),
            source,
        })?;
        let path = entry.path();
        let Ok(relative) = path.strip_prefix(&base) else {
            continue;
        };
        if below.is_match(relative) && path.is_file() {
            matches.push(
                path.components()
                    .filter(|c| *c != Component::CurDir)
                    .collect(),
            );
        }
    }
    Ok(matches)
}

#[cfg(test)]
mod tests;
