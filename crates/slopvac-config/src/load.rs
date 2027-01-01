//! Read a `slopvac.toml` and the configs it extends into an ordered list of files.

use std::collections::HashMap;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use ignore::gitignore::{Gitignore, GitignoreBuilder};
use serde_json::Value as Json;
use slopvac_model::{ConfigLayer, ConfigSource};

use crate::diag::{BudgetData, Code, ConfigBudget, Diagnostic};
use crate::discover::{home_ceiling, is_ceiling};
use crate::error::{ConfigError, Rejected, reason as io_reason};
use crate::files::{FilesError, FilesMatcher, is_under_root};
use crate::flatten::{Origin, flatten};
use crate::messages::{ConfigMessage, ConfigPhrase, ConfigText};
use crate::presets::Presets;
use crate::read::{
    MAX_CONFIG_BYTES, MAX_EXTENDS_APPLIED_BYTES, MAX_EXTENDS_BYTES, MAX_EXTENDS_DEPTH,
    MAX_EXTENDS_FILES, MAX_FILE_BLOCKS, MAX_INDEX_EXTRA, ReadFailure, read_text,
};
use crate::schema::validate_config;
use crate::source::Setting;
use crate::tree::{Node, Value, parse_toml};
use crate::version::check_version;

/// Which table a block came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockKind {
    /// An `[[overrides]]` block.
    Override,
    /// A `[[genres]]` block.
    Genre,
}

/// A glob-scoped patch.
#[derive(Debug, Clone)]
pub struct Block {
    /// Position in its table, from zero.
    pub index: usize,
    /// Which table it came from.
    pub kind: BlockKind,
    /// The `files` patterns, as written.
    pub files: Vec<String>,
    /// The settings it patches in, in layer `override`.
    pub settings: Vec<Setting>,
    order: usize,
    matcher: FilesMatcher,
}

impl Block {
    /// Whether the block applies to `rel`, a path relative to the project root.
    #[must_use]
    pub fn matches(&self, rel: &Path) -> bool {
        self.matcher.is_match(rel)
    }

    /// The genre this block assigns, if it is a `[[genres]]` block.
    #[must_use]
    pub fn genre(&self) -> Option<&str> {
        if self.kind != BlockKind::Genre {
            return None;
        }
        self.settings
            .iter()
            .find(|s| s.path == ["genre"])
            .and_then(|s| s.value.as_str())
    }
}

/// One parsed, validated config file.
#[derive(Debug, Clone)]
pub struct ConfigFile {
    /// Path shown in provenance.
    pub display: String,
    /// The file with its symlinks resolved, when it is a file on disk. It names the file's
    /// identity and decides whether a label is relative to the root or `<external>`.
    pub resolved: Option<PathBuf>,
    /// `extends` for an extended file, `project` for the nearest config.
    pub layer: ConfigLayer,
    /// The whole-file settings, outside `overrides` and `genres`.
    pub settings: Vec<Setting>,
    /// `[[genres]]` blocks, then `[[overrides]]` blocks, each in file order.
    pub blocks: Vec<Block>,
}

/// The nearest config of a project with everything it extends.
#[derive(Debug, Clone)]
pub struct LoadedConfig {
    /// Directory of the nearest config. Globs in every file match from here.
    pub root: PathBuf,
    /// Extended files first, in the order they apply, and the project config last.
    pub files: Vec<Arc<ConfigFile>>,
    dependencies: Vec<PathBuf>,
    exclude: Gitignore,
    /// The matcher of `listed_exclude` alone, without the built-in entries: what an enclosing
    /// config adds to the configs below it, which apply the built-in list themselves.
    listed_matcher: Gitignore,
    /// The list of the last layer that sets `exclude`, without the built-in entries.
    listed_exclude: Arc<Vec<String>>,
    /// The directory of the ancestor project config whose effective `plugins` list this config
    /// takes through `extends`, when it takes one ([`LoadedConfig::plugins_root`]).
    inherited_plugins_root: Option<PathBuf>,
    /// Each config that encloses this one, nearest first.
    outer: Vec<Enclosing>,
}

/// The `exclude` of a config that encloses another, as the enclosed config applies it.
#[derive(Debug, Clone)]
struct Enclosing {
    root: PathBuf,
    /// The effective list, built-in entries included. It decides the directory of the enclosed
    /// config: the enclosing config governs the walk down to it.
    exclude: Gitignore,
    /// The list the config states, without the built-in entries. It decides the files below the
    /// enclosed config, whose own built-in list applies there.
    listed: Gitignore,
}

impl LoadedConfig {
    /// Every file the load read, the config itself first and then each extended file in the
    /// order the load met it. The paths are absolute and lexically normalised, with no `..`,
    /// wherever the file sits relative to the root. A watcher compares them by equality.
    #[must_use]
    pub fn dependencies(&self) -> &[PathBuf] {
        &self.dependencies
    }
    /// The label of each file, in the order of [`LoadedConfig::files`], as a report shows it:
    /// relative to the root under it, with `..` for a file elsewhere in the same repository,
    /// else `<external>/<file name>` (policies.md, section 1.7). The same repository is the
    /// one whose nearest `.git` entry holds both the root and the file, so a nested repository
    /// is external. Two external files that share a name get `<external>/2/<file name>`,
    /// `<external>/3/<file name>` and so on, so no two files share a label. The lint report
    /// and `--explain-config` both use these labels.
    #[must_use]
    pub fn file_labels(&self) -> Vec<String> {
        use std::collections::{HashMap, HashSet};
        let mut used = HashSet::new();
        // One label per file, however many times an `extends` diamond applies it.
        let mut by_file: HashMap<String, String> = HashMap::new();
        self.files
            .iter()
            .map(|f| {
                let identity = f.resolved.as_ref().map_or_else(
                    || format!("pack\0{}", f.display),
                    |p| p.to_string_lossy().into_owned(),
                );
                if let Some(label) = by_file.get(&identity) {
                    return label.clone();
                }
                let lexical = self.root.join(&f.display);
                // Classify the resolved path. A file in another repository is external, even
                // below the root: a nested repository is another repository, however the
                // config reaches it. A link inside the root to a file outside it is external
                // unless that file is in the root's repository.
                let shown = match &f.resolved {
                    Some(real) if repository_of(real) != self.repository_root() => {
                        slopvac_fs::display_external(&lexical)
                    }
                    Some(real) if !real.starts_with(&self.root) => {
                        if self.repository_root().is_some() {
                            relative_display(real, &self.root)
                        } else {
                            slopvac_fs::display_external(&lexical)
                        }
                    }
                    _ => slopvac_fs::display_under_root(&lexical, &self.root),
                };
                let mut label = shown.clone();
                let mut n = 2;
                while !used.insert(label.clone()) {
                    label = match shown.strip_prefix("<external>/") {
                        Some(rest) => format!("<external>/{n}/{rest}"),
                        None => format!("{shown}#{n}"),
                    };
                    n += 1;
                }
                by_file.insert(identity, label.clone());
                label
            })
            .collect()
    }

    /// The repository that holds the root: the nearest directory at or above it that has a
    /// `.git` entry.
    fn repository_root(&self) -> Option<&Path> {
        repository_of(&self.root)
    }

    /// The label of the file whose `display` is given, from [`LoadedConfig::file_labels`].
    #[must_use]
    pub fn label_of(&self, display: &str) -> Option<String> {
        let at = self.files.iter().position(|f| f.display == display)?;
        self.file_labels().into_iter().nth(at)
    }

    /// `source` with its file shown as [`LoadedConfig::file_labels`] labels it, else as policies
    /// section 1.7 shows a path: relative to the root under it, else `<external>/<file name>`.
    /// A `front-matter` or `directive` source keeps its file: it names the document as the
    /// caller showed it when it read the block.
    #[must_use]
    pub fn labeled_source(&self, source: &ConfigSource) -> ConfigSource {
        use slopvac_model::ConfigLayer;
        if matches!(
            source.layer,
            ConfigLayer::FrontMatter | ConfigLayer::Directive
        ) {
            return source.clone();
        }
        let mut shown = source.clone();
        shown.file = source.file.as_deref().map(|file| {
            self.label_of(file).unwrap_or_else(|| {
                slopvac_fs::display_under_root(&self.root.join(file), &self.root)
            })
        });
        shown
    }

    /// The setting that gives a whole-run key its value: the last one that a config file
    /// sets, extended files first and the project config last. `None` when no file sets
    /// the key, so the core default applies.
    #[must_use]
    pub fn project_setting(&self, path: &[&str]) -> Option<&Setting> {
        self.files
            .iter()
            .flat_map(|f| f.settings.iter())
            .rfind(|s| s.path == path)
    }

    /// The project root that holds the lock of this config's `plugins` list. It is the root
    /// of this config, except when the list comes through `extends` from the project config of
    /// a directory above the root, unchanged: a nested config that extends the config of its
    /// repository inherits that config's effective plugins, and the lock that pins them sits
    /// beside that config (`docs/contract/config.md`, section 1.3.5). A list from any other
    /// file above the root, such as a fragment beside the root config, takes this config's
    /// own root: the root lock pins the list of the root config only.
    #[must_use]
    pub fn plugins_root(&self) -> PathBuf {
        self.inherited_plugins_root
            .clone()
            .unwrap_or_else(|| self.root.clone())
    }

    /// The final value of a whole-run key, from core defaults up through the config files.
    #[must_use]
    pub fn project_value(&self, path: &[&str]) -> Option<Json> {
        self.project_setting(path)
            .map(|s| s.value.clone())
            .or_else(|| {
                crate::resolve::core_defaults()
                    .into_iter()
                    .rfind(|s| s.path == path)
                    .map(|s| s.value)
            })
    }

    /// The `[[genres]]` blocks of every file as `(files, genre)` pairs, in the order they
    /// apply: extended files first, each file in block order. The last block whose `files`
    /// match a path assigns its genre, as in [`LoadedConfig::resolve`].
    #[must_use]
    pub fn genre_assignments(&self) -> Vec<(&[String], &str)> {
        self.files
            .iter()
            .flat_map(|f| f.blocks.iter())
            .filter_map(|b| Some((b.files.as_slice(), b.genre()?)))
            .collect()
    }

    /// A config with no files, for a project that has none: only the core defaults apply and
    /// nothing is excluded. `root` stands in for the project root, for shown and matched paths
    /// only: the core defaults have no project root, so [`LoadedConfig::project_root`] is
    /// `None` and nothing is read from `root` (config.md, section 2, rule 4).
    #[must_use]
    pub fn without_files(root: PathBuf) -> Self {
        Self {
            root,
            files: Vec::new(),
            dependencies: Vec::new(),
            exclude: Gitignore::empty(),
            listed_matcher: Gitignore::empty(),
            listed_exclude: Arc::default(),
            inherited_plugins_root: None,
            outer: Vec::new(),
        }
    }

    /// The `exclude` list of the last layer that sets it, in order and without the built-in
    /// entries that the effective list starts with. Empty when no layer sets it.
    #[must_use]
    pub fn listed_exclude(&self) -> &[String] {
        self.listed_exclude.as_slice()
    }

    /// This config with the `exclude` of `enclosing` and of every config that encloses it, so
    /// an exclusion that an outer config states reaches the files under this one. The built-in
    /// list of an outer config reaches them only when it covers the directory of this config:
    /// below it, this config applies the built-in list once, and a `!` pattern of its own can
    /// re-include a built-in directory.
    #[must_use]
    pub fn with_enclosing(mut self, enclosing: &LoadedConfig) -> Self {
        self.outer.push(Enclosing {
            root: enclosing.root.clone(),
            exclude: enclosing.exclude.clone(),
            listed: enclosing.listed_matcher.clone(),
        });
        self.outer.extend(enclosing.outer.iter().cloned());
        self
    }

    /// The `exclude` pattern, as a config states it, that puts `rel` outside the lint run, or
    /// `None` when none does. The config itself is asked first, then each enclosing config,
    /// nearest first: an enclosing exclusion cannot be undone from below. An enclosing config's
    /// built-in list counts only when it covers this config's directory. This config never
    /// excludes a path outside its root, but an enclosing config still matches it by its
    /// absolute path: a nested config linked from outside the repository has its root there,
    /// while its documents sit under the enclosing configs.
    #[must_use]
    pub fn excluded_by(&self, rel: &Path) -> Option<String> {
        let hit = |matcher: &Gitignore, rel: &Path| {
            if !is_under_root(rel) {
                return None;
            }
            match matcher.matched_path_or_any_parents(rel, false) {
                ignore::Match::Ignore(glob) => Some(shown_pattern(glob)),
                _ => None,
            }
        };
        hit(&self.exclude, rel).or_else(|| {
            let absolute = self.root.join(rel);
            self.outer.iter().find_map(|outer| {
                let inner = absolute.strip_prefix(&outer.root).ok()?;
                if !is_under_root(inner) {
                    return None;
                }
                match outer.listed.matched_path_or_any_parents(inner, false) {
                    ignore::Match::Ignore(glob) => return Some(shown_pattern(glob)),
                    ignore::Match::Whitelist(_) => return None,
                    ignore::Match::None => {}
                }
                // The built-in list of the enclosing config covers this config's directory
                // only through a built-in entry that no pattern of its own list overrides.
                let own_dir = self.root.strip_prefix(&outer.root).ok()?;
                match outer.exclude.matched_path_or_any_parents(own_dir, true) {
                    ignore::Match::Ignore(glob) if is_built_in(glob) => Some(shown_pattern(glob)),
                    _ => None,
                }
            })
        })
    }

    /// The built-in `exclude` pattern that puts `file` outside the lint run when no config
    /// applies, or `None` when none does. It is the list of [`LoadedConfig::excluded_by`]
    /// without a config of its own, built once. `file` is matched from the request root
    /// `root`, or from the nearest directory below `root` where the walk up for a config
    /// ends, so a nested repository is a boundary here as it is for discovery. A file
    /// outside `root` is not matched.
    #[must_use]
    pub fn default_excluded_by(root: &Path, file: &Path) -> Option<String> {
        static DEFAULT: std::sync::OnceLock<Gitignore> = std::sync::OnceLock::new();
        if !file.starts_with(root) {
            return None;
        }
        let home = home_ceiling();
        let base = file
            .ancestors()
            .skip(1)
            .take_while(|dir| *dir != root)
            .find(|dir| is_ceiling(dir, home.as_deref()))
            .unwrap_or(root);
        let rel = file.strip_prefix(base).ok()?;
        if !is_under_root(rel) {
            return None;
        }
        let matcher = DEFAULT.get_or_init(|| build_exclude(&[], Path::new(""), true));
        match matcher.matched_path_or_any_parents(rel, false) {
            ignore::Match::Ignore(glob) => Some(shown_pattern(glob)),
            _ => None,
        }
    }

    /// The directory of the project config, which its project files such as
    /// `.slopvac/terms.toml` sit under. `None` for the core defaults of
    /// [`LoadedConfig::without_files`], which read no project file.
    #[must_use]
    pub fn project_root(&self) -> Option<&Path> {
        (!self.files.is_empty()).then_some(self.root.as_path())
    }

    /// Whether `rel`, a path relative to the project root, is outside the lint run, by this
    /// config's `exclude` or by that of an enclosing config, as [`LoadedConfig::excluded_by`]
    /// decides it.
    #[must_use]
    pub fn is_excluded(&self, rel: &Path) -> bool {
        self.excluded_by(rel).is_some()
    }
}

/// Load the config at `path` and everything it extends.
pub fn load(path: &Path, presets: &dyn Presets) -> Result<LoadedConfig, ConfigError> {
    load_labeled(path, &path.display().to_string(), presets)
}

/// Load the config at `path`, naming it `label` in errors. Use it when `path` is an absolute
/// form of what the user typed, so a failure shows the user's own words.
pub fn load_labeled(
    path: &Path,
    label: &str,
    presets: &dyn Presets,
) -> Result<LoadedConfig, ConfigError> {
    load_counted(path, label, presets).map(|(config, _)| config)
}

/// Load `text` as the config at `path`, and everything it extends, naming it `label` in
/// errors. `path` says where the file would sit, and only its directory must exist. Use it
/// for a config that is not on disk yet, such as the one `slopvac migrate` would write.
///
/// # Errors
/// As [`load_labeled`]: a `config-too-large` error when `text` is over
/// [`crate::MAX_CONFIG_BYTES`], and a `config-io` error when the directory of `path` cannot
/// be resolved.
pub fn load_text(
    path: &Path,
    label: &str,
    text: String,
    presets: &dyn Presets,
) -> Result<LoadedConfig, ConfigError> {
    load_text_in(path, label, text, presets, None)
}

/// A reader for the files that `extends` entries name, for [`load_text_reading`]. It takes the
/// lexically normalised path of an entry and returns the text of the file there, which should
/// be at most [`crate::MAX_CONFIG_BYTES`].
///
/// The path is not confined to the directory of the loaded config: an entry such as
/// `../x.toml` reaches the callback as a path outside it. The loader checks the aggregate
/// byte limits of the `extends` graph only after the callback returns, so a reader must
/// enforce its own confinement and read limits, and must read without blocking.
pub type ReadExtended<'r> = dyn FnMut(&Path) -> std::io::Result<String> + 'r;

/// [`load_text`], with `read` in place of the loader's own read of each file that an `extends`
/// entry names. The loader checks its `extends` budgets before each read and parses the text
/// only after `read` returns it, so a caller can refuse a file, or check its text, before the
/// loader parses it. A file that several entries name is read once.
///
/// `read` can receive paths outside the config directory, and the aggregate byte limits are
/// checked after it returns. The caller must enforce confinement and read limits itself.
///
/// # Errors
/// As [`load_text`]. An error from `read` refuses the entry as a failed read does: a not-found
/// error is `config-extends-missing`, and any other is `config-io`.
pub fn load_text_reading(
    path: &Path,
    label: &str,
    text: String,
    presets: &dyn Presets,
    read: &mut ReadExtended<'_>,
) -> Result<LoadedConfig, ConfigError> {
    load_text_in(path, label, text, presets, Some(read))
}

fn load_text_in(
    path: &Path,
    label: &str,
    text: String,
    presets: &dyn Presets,
    read: Option<&mut ReadExtended<'_>>,
) -> Result<LoadedConfig, ConfigError> {
    if text.len() as u64 > MAX_CONFIG_BYTES {
        return Err(ConfigError::TooLarge {
            path: label.to_owned(),
            cap: MAX_CONFIG_BYTES,
            file: None,
        });
    }
    let dir = path.parent().filter(|p| !p.as_os_str().is_empty());
    let dir = fs::canonicalize(dir.unwrap_or_else(|| Path::new(".")))
        .map_err(|source| ConfigError::io(label, source))?;
    let abs = match path.file_name() {
        Some(name) => dir.join(name),
        None => dir.join(crate::discover::FILE_NAME),
    };
    load_from(&abs, text, presets, read).map(|(config, _)| config)
}

/// The `config-parse` diagnostic of a TOML document that did not parse. A parser failure has no
/// span, so the diagnostic points at the start of the text.
pub(crate) fn parse_diagnostic(e: crate::tree::ParseError) -> Diagnostic {
    Diagnostic {
        code: Code::Parse,
        message: ConfigText::NotValidToml { detail: e.message }.to_string(),
        label: ConfigPhrase::LabelParserStopped.text(),
        span: e.span.unwrap_or(0..0),
        help: None,
        path: Vec::new(),
        excerpt: !e.parser_failure,
        located: !e.parser_failure,
        data: None,
    }
}

/// Check `text` against the config schema on its own: its TOML, its `schema_version`, its keys,
/// their types and values, and its `exclude` patterns. Nothing it names is resolved: no config
/// it extends and no style it lists is read. A plugin checks the configs it ships with this,
/// because what they name depends on the project that extends them.
///
/// # Errors
/// A `config-too-large` error when `text` is over [`crate::MAX_CONFIG_BYTES`], and a rejection
/// that carries the diagnostics when the text breaks the schema. `label` names the file in both.
pub fn check_text(label: &str, text: String) -> Result<(), ConfigError> {
    if text.len() as u64 > MAX_CONFIG_BYTES {
        return Err(ConfigError::TooLarge {
            path: label.to_owned(),
            cap: MAX_CONFIG_BYTES,
            file: None,
        });
    }
    let diagnostics = match parse_toml(&text) {
        Ok(tree) => {
            if let Err(d) = check_version(&tree, &text) {
                vec![d]
            } else {
                let mut diagnostics = validate_config(&tree, &text);
                if diagnostics.is_empty() {
                    check_exclude(&tree, &mut diagnostics);
                }
                diagnostics
            }
        }
        Err(e) => vec![parse_diagnostic(e)],
    };
    if diagnostics.is_empty() {
        return Ok(());
    }
    Err(ConfigError::Rejected(Box::new(Rejected {
        file: label.to_owned(),
        path: None,
        reads: Vec::new(),
        unloaded: None,
        unloaded_label: None,
        text,
        diagnostics,
    })))
}

/// As [`load_labeled`], also returning how many files were read.
fn load_counted(
    path: &Path,
    label: &str,
    presets: &dyn Presets,
) -> Result<(LoadedConfig, usize), ConfigError> {
    let abs = fs::canonicalize(path).map_err(|source| ConfigError::io(label, source))?;
    let text = ConfigError::read_config(&abs, label)?;
    load_from(&abs, text, presets, None)
}

/// Load `text` as the config at the absolute path `abs`, and everything it extends.
fn load_from(
    abs: &Path,
    text: String,
    presets: &dyn Presets,
    read: Option<&mut ReadExtended<'_>>,
) -> Result<(LoadedConfig, usize), ConfigError> {
    let root = abs.parent().map_or_else(PathBuf::new, Path::to_path_buf);
    let mut loader = Loader {
        root: &root,
        presets,
        read,
        stack: Vec::new(),
        files: Vec::new(),
        expanded: HashMap::new(),
        applied_bytes: 0,
        deepest: 0,
        bytes: text.len() as u64,
        reads: 1,
        attempted: vec![abs.to_path_buf()],
    };
    let outcome = loader.load_text(
        &Key::Path(abs.to_path_buf()),
        &relative_display(abs, &root),
        text,
        ConfigLayer::Project,
    );
    if let Err(error) = outcome {
        return Err(error.with_reads(loader.attempted));
    }
    let listed_exclude = listed_exclude(&loader.files);
    let exclude = build_exclude(&listed_exclude, &root, true);
    let listed_matcher = build_exclude(&listed_exclude, &root, false);
    let inherited_plugins_root = inherited_plugins_root(&loader.files, &loader.expanded, &root);
    let reads = loader.reads;
    let dependencies = loader.attempted;
    let files = loader.files.into_iter().map(|a| a.file).collect();
    Ok((
        LoadedConfig {
            root,
            files,
            dependencies,
            exclude,
            listed_matcher,
            listed_exclude: Arc::new(listed_exclude),
            inherited_plugins_root,
            outer: Vec::new(),
        },
        reads,
    ))
}

/// The marker that [`build_exclude`] gives a built-in entry as its source, so a match reports
/// the entry as the built-in list writes it.
const BUILT_IN: &str = "<built-in>";

/// The list of the last layer that sets `exclude`.
fn listed_exclude(files: &[Applied]) -> Vec<String> {
    files
        .iter()
        .flat_map(|a| a.file.settings.iter())
        .rfind(|s| s.path == ["exclude"])
        .and_then(|s| s.value.as_array())
        .into_iter()
        .flatten()
        .filter_map(Json::as_str)
        .map(str::to_owned)
        .collect()
}

/// The effective `plugins` value of `files`, applied in order: the value of the last one that
/// sets the key.
fn plugins_value<'a>(files: impl DoubleEndedIterator<Item = &'a Applied>) -> Option<&'a Json> {
    files.rev().find_map(|a| {
        a.file
            .settings
            .iter()
            .rfind(|s| s.path == ["plugins"])
            .map(|s| &s.value)
    })
}

/// The directory of the project config, above `root`, whose effective `plugins` list a config
/// with the applications `files` takes through `extends`, or `None` when it takes none. The
/// winning declaration must come from an extended file within what that project config
/// expands to, and the two effective lists must be equal: a list from a fragment beside the
/// project config, or one that a later file changes, keeps the lock of `root`. The nearest such
/// directory wins.
fn inherited_plugins_root(
    files: &[Applied],
    expanded: &HashMap<Key, Expansion>,
    root: &Path,
) -> Option<PathBuf> {
    let last = files
        .iter()
        .rfind(|a| a.file.settings.iter().any(|s| s.path == ["plugins"]))?;
    if last.file.layer != ConfigLayer::Extends {
        return None;
    }
    let value = plugins_value(files.iter())?;
    let root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    expanded
        .iter()
        .filter_map(|(key, expansion)| {
            // The entry, not the file it resolves to, names the project config: a
            // `slopvac.toml` that links to another file in its directory is still the project
            // config that discovery finds there.
            let Key::Path(entry) = key else {
                return None;
            };
            let is_project_config = entry.file_name()? == crate::discover::FILE_NAME;
            let dir = fs::canonicalize(entry.parent()?).ok()?;
            let above = root.starts_with(&dir) && dir != root;
            let through = expansion
                .files
                .iter()
                .any(|a| Arc::ptr_eq(&a.file, &last.file));
            let same = plugins_value(expansion.files.iter()) == Some(value);
            (is_project_config && above && through && same).then_some(dir)
        })
        .max_by_key(|dir| dir.components().count())
}

/// The matcher of the effective list: the built-in entries when `built_in` is set, then
/// `listed`. A built-in `**/<name>/**` entry is compiled as the directory `**/<name>/`, so it
/// matches the directory itself and a `!` pattern that names the directory brings its files
/// back. A pattern of `listed` that restates the entry matches every file below it.
fn build_exclude(listed: &[String], root: &Path, built_in: bool) -> Gitignore {
    let mut builder = GitignoreBuilder::new(root);
    for entry in crate::schema::DEFAULT_EXCLUDE.iter().filter(|_| built_in) {
        let line = entry
            .strip_suffix("/**")
            .map_or_else(|| (*entry).to_owned(), |dir| format!("{dir}/"));
        let _ = builder.add_line(Some(PathBuf::from(BUILT_IN)), &line);
    }
    for p in listed {
        // Patterns were validated as non-empty strings; a glob the matcher cannot compile is skipped
        // here and reported against its block or file by `compile`.
        let _ = builder.add_line(None, p);
    }
    builder.build().unwrap_or_else(|_| Gitignore::empty())
}

/// Whether `glob` is an entry of the built-in list.
fn is_built_in(glob: &ignore::gitignore::Glob) -> bool {
    glob.from().is_some_and(|f| f == Path::new(BUILT_IN))
}

/// The pattern of `glob` as the list that holds it writes it.
fn shown_pattern(glob: &ignore::gitignore::Glob) -> String {
    let original = glob.original();
    if is_built_in(glob) && original.ends_with('/') {
        format!("{original}**")
    } else {
        original.to_owned()
    }
}

/// Lexically normalise `path`, as every other part of slopvac does, so a path that a watcher
/// compares is spelled the one way.
fn normalise(path: &Path) -> PathBuf {
    slopvac_fs::lexical_normalize(path)
}

/// The file an `extends` entry `name` names from the directory `base`, as opening the path
/// reaches it.
#[derive(Debug)]
struct ExtendsPath {
    /// The path with `.` dropped and each `..` applied as opening the path applies it: after a
    /// link, to the directory the link resolves to. A path without a link before a `..` is
    /// the lexical fold, so a watcher compares it as it compares the path of any other file.
    key: PathBuf,
    /// The path to read and to name in an error. It is `key`, unless a `..` follows a name
    /// that is not a directory, such as a missing one: opening such a path fails, and no fold
    /// places it. Then it is the path as the entry spells it.
    opened: PathBuf,
}

impl ExtendsPath {
    fn join(base: &Path, name: &str) -> Self {
        let joined = base.join(name);
        let mut key = PathBuf::new();
        let mut placed = true;
        for component in joined.components() {
            match component {
                Component::CurDir => {}
                Component::ParentDir => {
                    placed = placed && resolve_before_parent(&mut key);
                    key.pop();
                }
                other => key.push(other),
            }
        }
        let opened = if placed { key.clone() } else { joined };
        Self { key, opened }
    }
}

/// Make `dir` ready for a `..` as opening a path does: a link becomes the directory it
/// resolves to. Returns false when `dir` is not a directory, as when it is missing: opening a
/// path fails there.
fn resolve_before_parent(dir: &mut PathBuf) -> bool {
    let Ok(real) = fs::canonicalize(&*dir) else {
        return false;
    };
    if !real.is_dir() {
        return false;
    }
    if fs::symlink_metadata(&*dir).is_ok_and(|meta| meta.file_type().is_symlink()) {
        *dir = real;
    }
    true
}

/// Whether two path components name the same place. A verbatim prefix (`\\?\C:`) and its plain
/// form (`C:`) are the same drive, and `Path` equality treats them as different.
fn same_component(a: Component<'_>, b: Component<'_>) -> bool {
    use std::path::Prefix::{Disk, UNC, VerbatimDisk, VerbatimUNC};
    let (Component::Prefix(a), Component::Prefix(b)) = (a, b) else {
        return a == b;
    };
    match (a.kind(), b.kind()) {
        (Disk(x) | VerbatimDisk(x), Disk(y) | VerbatimDisk(y)) => x.eq_ignore_ascii_case(&y),
        (UNC(s1, h1) | VerbatimUNC(s1, h1), UNC(s2, h2) | VerbatimUNC(s2, h2)) => {
            s1.eq_ignore_ascii_case(s2) && h1.eq_ignore_ascii_case(h2)
        }
        (x, y) => x == y,
    }
}

/// The repository that holds `path`: the nearest directory at or above it that has a `.git`
/// entry, as a directory or a file.
fn repository_of(path: &Path) -> Option<&Path> {
    path.ancestors().find(|d| d.join(".git").exists())
}

/// The path of `file` relative to `root`, with `..` for each directory it climbs out of.
///
/// A file that shares no prefix with the root, such as one on another drive or UNC share, has no
/// relative form. It shows as `<external>/<file name>`, the form policies.md section 1.7 gives to
/// a path outside the root, so a report never carries an absolute path.
fn relative_display(file: &Path, root: &Path) -> String {
    let file = normalise(file);
    let f: Vec<_> = file.components().collect();
    let r: Vec<_> = root.components().collect();
    let common = f
        .iter()
        .zip(&r)
        .take_while(|(a, b)| same_component(**a, **b))
        .count();
    if common == 0 {
        let name = file
            .file_name()
            .map_or_else(String::new, |n| format!("/{}", n.to_string_lossy()));
        return format!("<external>{name}");
    }
    // `/` on every platform, so provenance reads the same in reports on Windows.
    let mut parts: Vec<String> = vec!["..".to_owned(); r.len() - common];
    parts.extend(
        f[common..]
            .iter()
            .map(|c| c.as_os_str().to_string_lossy().into_owned()),
    );
    parts.join("/")
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Key {
    Path(PathBuf),
    Plugin(String),
}

/// One application of a parsed config file. The file is shared, so an application beyond the
/// first copies a pointer and not the settings.
#[derive(Clone)]
struct Applied {
    file: Arc<ConfigFile>,
    /// Bytes of the file's text, for the applied-bytes budget.
    bytes: u64,
}

/// What an extended file expanded to, kept so a later reference copies pointers only.
#[derive(Clone)]
struct Expansion {
    /// The applications in order, the file's own last.
    files: Vec<Applied>,
    /// Levels the subtree spans, the file itself included: a file with no `extends` is 1.
    height: usize,
}

/// An `extends` entry that is refused: the diagnostic code, message, help and any budget detail.
struct Refusal {
    code: Code,
    message: String,
    help: Option<String>,
    data: Option<Box<BudgetData>>,
    /// The label of the extended file that `message` quotes, for [`Rejected::unloaded_label`].
    names: Option<String>,
}

impl Refusal {
    fn new(code: Code, message: String, help: Option<String>) -> Self {
        Self {
            code,
            message,
            help,
            data: None,
            names: None,
        }
    }

    /// This refusal, recording that its message quotes the extended file as `label`.
    fn naming(mut self, label: String) -> Self {
        self.names = Some(label);
        self
    }
}

struct Loader<'a, 'r> {
    root: &'a Path,
    presets: &'a dyn Presets,
    /// The caller's read of an extended file, in place of [`read_text`].
    read: Option<&'a mut ReadExtended<'r>>,
    stack: Vec<(Key, String)>,
    files: Vec<Applied>,
    /// For each extended file already loaded, the files it expanded to, in apply order. A file
    /// that several others extend is read and parsed once and its expansion is copied after that.
    expanded: HashMap<Key, Expansion>,
    /// The deepest level reached so far in the subtree being loaded.
    deepest: usize,
    /// Bytes of text of the extended files applied or reserved so far, one count per application.
    applied_bytes: u64,
    /// Bytes read so far from distinct reads.
    bytes: u64,
    /// Files read so far.
    reads: usize,
    /// Every path the load reached, in the order it met them, each once. A path that cannot be
    /// read is on the list too.
    attempted: Vec<PathBuf>,
}

/// The file a key names, when it names one.
fn key_path(key: &Key) -> Option<PathBuf> {
    match key {
        Key::Path(p) => Some(p.clone()),
        Key::Plugin(_) => None,
    }
}

impl Loader<'_, '_> {
    fn load_text(
        &mut self,
        key: &Key,
        display: &str,
        text: String,
        layer: ConfigLayer,
    ) -> Result<(), ConfigError> {
        let label = self.error_label(key, display);
        let reject = |text: String, diagnostics: Vec<Diagnostic>| {
            ConfigError::Rejected(Box::new(Rejected {
                file: label.clone(),
                path: key_path(key),
                reads: Vec::new(),
                unloaded: None,
                unloaded_label: None,
                text,
                diagnostics,
            }))
        };
        let tree = match parse_toml(&text) {
            Ok(t) => t,
            Err(e) => return Err(reject(text, vec![parse_diagnostic(e)])),
        };
        if let Err(d) = check_version(&tree, &text) {
            return Err(reject(text, vec![d]));
        }
        if let Some(d) = self.check_block_count(&tree, key, display) {
            return Err(reject(text, vec![d]));
        }
        if let Some(d) = self.check_index_count(&tree, key, display) {
            return Err(reject(text, vec![d]));
        }
        let mut diagnostics = validate_config(&tree, &text);
        if diagnostics.is_empty() {
            check_exclude(&tree, &mut diagnostics);
            self.check_styles(&tree, &mut diagnostics);
        }
        let blocks = if diagnostics.is_empty() {
            self.blocks(&tree, display, &text, &mut diagnostics)
        } else {
            Vec::new()
        };
        if !diagnostics.is_empty() {
            return Err(reject(text, diagnostics));
        }
        self.stack.push((key.clone(), display.to_owned()));
        let extended = self.extend(&tree, key, &text, display);
        self.stack.pop();
        extended?;
        let settings = flatten(
            &tree,
            Origin {
                layer,
                file: display,
                text: &text,
            },
            &["schema_version", "extends", "overrides", "genres"],
        );
        self.files.push(Applied {
            file: Arc::new(ConfigFile {
                display: display.to_owned(),
                resolved: match key {
                    Key::Path(p) => Some(fs::canonicalize(p).unwrap_or_else(|_| p.clone())),
                    Key::Plugin(_) => None,
                },
                layer,
                settings,
                blocks,
            }),
            bytes: text.len() as u64,
        });
        Ok(())
    }

    /// How a file is named in an error: relative to the project root when it sits under it,
    /// else `<external>/<file name>`. Provenance keeps the fuller relative form; an error
    /// must not show the directories beside or above the root (policies.md, 1.7).
    fn error_label(&self, key: &Key, display: &str) -> String {
        match key {
            Key::Path(p) => safe_display(p, self.root),
            Key::Plugin(_) => display.to_owned(),
        }
    }

    /// Refuse a file that lists more than [`MAX_INDEX_EXTRA`] `[[index.extra]]` entries, before
    /// the schema check, the duplicate-name scan or any fetch.
    fn check_index_count(&self, tree: &Node, key: &Key, display: &str) -> Option<Diagnostic> {
        let extra = tree.get("index").and_then(|index| index.get("extra"))?;
        let Value::Array(items) = &extra.value else {
            return None;
        };
        if items.len() <= MAX_INDEX_EXTRA {
            return None;
        }
        let refusal = self.over_budget(key, display, ConfigBudget::IndexExtra);
        Some(Diagnostic {
            code: refusal.code,
            message: refusal.message,
            label: ConfigPhrase::LabelTooManyIndexes.text(),
            span: items.first().map_or(0..0, |first| first.span.clone()),
            help: refusal.help,
            path: vec!["index".to_owned(), "extra".to_owned()],
            excerpt: true,
            located: true,
            data: refusal.data,
        })
    }

    /// Refuse a file that lists more than [`MAX_FILE_BLOCKS`] `[[genres]]` and `[[overrides]]`
    /// blocks, before the schema check or any block compiles a glob matcher.
    fn check_block_count(&self, tree: &Node, key: &Key, display: &str) -> Option<Diagnostic> {
        let mut count = 0usize;
        let mut span = None;
        for table in ["genres", "overrides"] {
            if let Some(
                node @ Node {
                    value: Value::Array(items),
                    ..
                },
            ) = tree.get(table)
            {
                count += items.len();
                span.get_or_insert_with(|| node.span.clone());
            }
        }
        if count <= MAX_FILE_BLOCKS {
            return None;
        }
        let refusal = self.over_budget(key, display, ConfigBudget::FileBlocks);
        Some(Diagnostic {
            code: refusal.code,
            message: refusal.message,
            label: ConfigPhrase::LabelTooManyBlocks.text(),
            span: span.unwrap_or(0..0),
            help: refusal.help,
            path: Vec::new(),
            excerpt: true,
            located: true,
            data: refusal.data,
        })
    }

    /// Report a `styles` list that the provider cannot load for a reason that must stop the run.
    fn check_styles(&self, tree: &Node, diagnostics: &mut Vec<Diagnostic>) {
        let Some(node) = tree.get("styles") else {
            return;
        };
        let Value::Array(items) = &node.value else {
            return;
        };
        let listed: Vec<String> = items
            .iter()
            .filter_map(|n| n.as_str().map(str::to_owned))
            .collect();
        if let Err(failure) = self.presets.check_styles(&listed) {
            diagnostics.push(Diagnostic {
                code: failure.code,
                message: failure.message,
                label: ConfigPhrase::LabelListedHere.text(),
                span: node.span.clone(),
                help: None,
                path: vec!["styles".into()],
                excerpt: true,
                located: true,
                data: None,
            });
        }
    }

    fn blocks(
        &self,
        tree: &Node,
        display: &str,
        text: &str,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> Vec<Block> {
        let mut out = Vec::new();
        for (table, kind) in [
            ("genres", BlockKind::Genre),
            ("overrides", BlockKind::Override),
        ] {
            let Some(Node {
                value: Value::Array(items),
                ..
            }) = tree.get(table)
            else {
                continue;
            };
            let mut seen: HashMap<Vec<String>, usize> = HashMap::new();
            for (index, item) in items.iter().enumerate() {
                let files = strings(item.get("files"));
                let mut scope = files
                    .iter()
                    .map(|f| f.trim().to_owned())
                    .collect::<Vec<_>>();
                scope.sort();
                scope.dedup();
                let files_node = item.get("files");
                let span = files_node.map_or_else(|| item.span.clone(), |n| n.span.clone());
                if let Some(first) = seen.get(&scope) {
                    diagnostics.push(Diagnostic {
                        code: Code::DuplicateScope,
                        message: ConfigText::ScopeRepeats {
                            table: table.to_owned(),
                            index: index.to_string(),
                            first: first.to_string(),
                        }
                        .to_string(),
                        label: ConfigPhrase::LabelSameFiles.text(),
                        span,
                        help: Some(ConfigPhrase::HelpMergeBlocks.text()),
                        path: vec![table.into(), index.to_string(), "files".into()],
                        excerpt: true,
                        located: true,
                        data: None,
                    });
                    continue;
                }
                seen.insert(scope, index);
                let matcher = match FilesMatcher::new(&files, self.root) {
                    Ok(m) => m,
                    Err(msg) => {
                        diagnostics.push(Diagnostic {
                            code: Code::InvalidValue,
                            message: ConfigText::FilesPatternBad {
                                detail: reason(&msg),
                            }
                            .to_string(),
                            label: ConfigPhrase::LabelBadPattern.text(),
                            span,
                            help: None,
                            path: vec![table.into(), index.to_string(), "files".into()],
                            excerpt: true,
                            located: true,
                            data: None,
                        });
                        continue;
                    }
                };
                let skip: &[&str] = &["files"];
                out.push(Block {
                    index,
                    kind,
                    order: item.span.start,
                    files,
                    settings: flatten(
                        item,
                        Origin {
                            layer: ConfigLayer::Override,
                            file: display,
                            text,
                        },
                        skip,
                    ),
                    matcher,
                });
            }
        }
        out.sort_by_key(|b| b.order);
        out
    }

    /// The refusal for passing `budget` while loading the `extends` entry of the file `key`
    /// names. The message names only the file, relative to the root, and the limit.
    fn over_budget(&self, key: &Key, display: &str, budget: ConfigBudget) -> Refusal {
        let path = match key {
            Key::Path(p) => slopvac_fs::display_under_root(p, self.root),
            Key::Plugin(_) => display.to_owned(),
        };
        let path_text = path.clone();
        let (limit, message, help) = match budget {
            ConfigBudget::ExtendsDepth => {
                let limit = MAX_EXTENDS_DEPTH as u64;
                let message = ConfigText::BudgetDepth {
                    path: path_text,
                    limit,
                };
                (limit, message, ConfigPhrase::HelpFlattenChain)
            }
            ConfigBudget::ExtendsFiles => {
                let limit = MAX_EXTENDS_FILES as u64;
                let message = ConfigText::BudgetFiles {
                    path: path_text,
                    limit,
                };
                (limit, message, ConfigPhrase::HelpRemoveRepeatedFiles)
            }
            ConfigBudget::ExtendsBytes => {
                let limit = MAX_EXTENDS_BYTES;
                let message = ConfigText::BudgetBytes {
                    path: path_text,
                    limit,
                };
                (limit, message, ConfigPhrase::HelpRemoveOrSplit)
            }
            ConfigBudget::FileBlocks => {
                let limit = MAX_FILE_BLOCKS as u64;
                let message = ConfigText::BudgetBlocks {
                    path: path_text,
                    limit,
                };
                (limit, message, ConfigPhrase::HelpMergeOrSplitBlocks)
            }
            ConfigBudget::IndexExtra => {
                let limit = MAX_INDEX_EXTRA as u64;
                let message = ConfigText::BudgetIndexExtra {
                    path: path_text,
                    limit,
                };
                (limit, message, ConfigPhrase::HelpRemoveIndexes)
            }
            ConfigBudget::ExtendsAppliedBytes => {
                let limit = MAX_EXTENDS_APPLIED_BYTES;
                let message = ConfigText::BudgetAppliedBytes {
                    path: path_text,
                    limit,
                };
                (limit, message, ConfigPhrase::HelpRemoveRepeatedLarge)
            }
        };
        Refusal {
            code: Code::BudgetExceeded,
            message: message.to_string(),
            help: Some(help.text()),
            data: Some(Box::new(BudgetData {
                budget,
                limit,
                path,
            })),
            names: None,
        }
    }

    /// Extended files on the stack that have not been applied yet, so each is still to come.
    fn pending(&self) -> usize {
        self.stack.len().saturating_sub(1)
    }

    /// Refuse a file that is not cached when it nests too deep or would pass the file budget.
    fn check_fresh(&self, key: &Key, display: &str) -> Result<(), Refusal> {
        if self.stack.len() > MAX_EXTENDS_DEPTH {
            return Err(self.over_budget(key, display, ConfigBudget::ExtendsDepth));
        }
        if self.files.len() + self.pending() + 1 > MAX_EXTENDS_FILES {
            return Err(self.over_budget(key, display, ConfigBudget::ExtendsFiles));
        }
        Ok(())
    }

    /// Apply the cached expansion of `target`, if there is one. The depth, file and byte
    /// budgets are checked before any application is added. Returns whether it applied.
    fn apply_cached(&mut self, target: &Key, key: &Key, display: &str) -> Result<bool, Refusal> {
        let Some(done) = self.expanded.get(target).cloned() else {
            return Ok(false);
        };
        let deepest = self.stack.len() + done.height - 1;
        if deepest > MAX_EXTENDS_DEPTH {
            return Err(self.over_budget(key, display, ConfigBudget::ExtendsDepth));
        }
        if self.files.len() + self.pending() + done.files.len() > MAX_EXTENDS_FILES {
            return Err(self.over_budget(key, display, ConfigBudget::ExtendsFiles));
        }
        let bytes: u64 = done.files.iter().map(|a| a.bytes).sum();
        if !self.reserve_applied(bytes) {
            return Err(self.over_applied(key, display));
        }
        self.deepest = self.deepest.max(deepest);
        self.files.extend(done.files);
        Ok(true)
    }

    /// Load an extended file that is not cached, and cache its expansion.
    fn load_fresh(&mut self, target: Key, shown: &str, body: String) -> Result<(), ConfigError> {
        let level = self.stack.len();
        let outer = std::mem::replace(&mut self.deepest, level);
        let start = self.files.len();
        self.load_text(&target, shown, body, ConfigLayer::Extends)?;
        let height = self.deepest - level + 1;
        self.deepest = self.deepest.max(outer);
        let files = self.files[start..].to_vec();
        self.expanded.insert(target, Expansion { files, height });
        Ok(())
    }

    /// Count `bytes` more applied text, or return false when that passes the applied-bytes budget.
    fn reserve_applied(&mut self, bytes: u64) -> bool {
        let total = self.applied_bytes.saturating_add(bytes);
        if total > MAX_EXTENDS_APPLIED_BYTES {
            return false;
        }
        self.applied_bytes = total;
        true
    }

    fn over_applied(&self, key: &Key, display: &str) -> Refusal {
        self.over_budget(key, display, ConfigBudget::ExtendsAppliedBytes)
    }

    /// Read the extended file at `opened`, which the entry `name` names.
    fn read_extended(&mut self, opened: Option<&Path>, name: &str) -> Result<String, Refusal> {
        let Some(p) = opened else {
            return Ok(String::new());
        };
        let text = match self.read.as_deref_mut() {
            Some(read) => read(p)
                .map_err(|e| {
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                    ) {
                        ReadFailure::Missing(e)
                    } else {
                        ReadFailure::Io(e)
                    }
                })
                .and_then(|text| {
                    if text.len() as u64 > MAX_CONFIG_BYTES {
                        Err(ReadFailure::TooLarge(MAX_CONFIG_BYTES))
                    } else {
                        Ok(text)
                    }
                }),
            None => read_text(p, MAX_CONFIG_BYTES),
        };
        text.map_err(|e| match e {
            ReadFailure::TooLarge(cap) => Refusal::new(
                Code::TooLarge,
                ConfigText::ExtendedTooLarge {
                    name: name.to_owned(),
                    cap,
                }
                .to_string(),
                Some(ConfigPhrase::HelpSplitFile.text()),
            ),
            ReadFailure::Missing(e) => Refusal::new(
                Code::ExtendsMissing,
                ConfigText::ExtendedUnreadable {
                    path: safe_display(p, self.root),
                    detail: io_reason(&e).to_owned(),
                }
                .to_string(),
                Some(ConfigPhrase::HelpRelativeToEntry.text()),
            )
            .naming(safe_display(p, self.root)),
            ReadFailure::Io(e) => Refusal::new(
                Code::Io,
                ConfigMessage::Io {
                    path: safe_display(p, self.root),
                    reason: io_reason(&e).to_owned(),
                }
                .to_string(),
                Some(ConfigPhrase::HelpRelativeToEntry.text()),
            )
            .naming(safe_display(p, self.root)),
        })
    }

    /// Record `target` as reached, the first time only. Returns the path when this call
    /// recorded it.
    fn record(&mut self, target: &Key) -> Option<PathBuf> {
        let Key::Path(p) = target else {
            return None;
        };
        if self.attempted.contains(p) {
            return None;
        }
        self.attempted.push(p.clone());
        Some(p.clone())
    }

    /// The file that the `extends` entry `name` of the file `key` names: from the directory of
    /// that file, or from the project root for a plugin config.
    fn extends_path(&self, key: &Key, name: &str) -> ExtendsPath {
        let base = match key {
            Key::Path(p) => p.parent().map_or_default(Path::to_path_buf),
            Key::Plugin(_) => self.root.to_path_buf(),
        };
        ExtendsPath::join(&base, name)
    }

    /// Count a read of `bytes` for an `extends` entry of the file `key`, against the limits on
    /// the bytes read and applied.
    fn charge_extended(&mut self, bytes: u64, key: &Key, display: &str) -> Result<(), Refusal> {
        self.reads += 1;
        self.bytes += bytes;
        if self.bytes > MAX_EXTENDS_BYTES {
            return Err(self.over_budget(key, display, ConfigBudget::ExtendsBytes));
        }
        // Reserve the file's bytes before it loads, so its own `extends` entries see them.
        if !self.reserve_applied(bytes) {
            return Err(self.over_applied(key, display));
        }
        Ok(())
    }

    fn extend(
        &mut self,
        tree: &Node,
        key: &Key,
        text: &str,
        display: &str,
    ) -> Result<(), ConfigError> {
        let Some(Node {
            value: Value::Array(entries),
            ..
        }) = tree.get("extends")
        else {
            return Ok(());
        };
        for entry in entries {
            let name = entry.as_str().unwrap_or_default();
            let label = self.error_label(key, display);
            let fail = |r: Refusal| {
                ConfigError::Rejected(Box::new(Rejected {
                    file: label.clone(),
                    path: key_path(key),
                    reads: Vec::new(),
                    unloaded: None,
                    unloaded_label: r.names,
                    text: text.to_owned(),
                    diagnostics: vec![Diagnostic {
                        code: r.code,
                        message: r.message,
                        label: ConfigPhrase::LabelExtendedHere.text(),
                        span: entry.span.clone(),
                        help: r.help,
                        path: vec!["extends".into()],
                        excerpt: true,
                        located: true,
                        data: r.data,
                    }],
                }))
            };
            let (target, shown, body, opened) = if is_plugin_ref(name) {
                let Some(file) = self.presets.plugin_config(name) else {
                    return Err(fail(Refusal::new(
                        Code::ExtendsMissing,
                        ConfigText::NoPluginConfig {
                            name: name.to_owned(),
                        }
                        .to_string(),
                        None,
                    )));
                };
                (
                    Key::Plugin(name.to_owned()),
                    file.display,
                    Some(file.text),
                    None,
                )
            } else {
                let path = self.extends_path(key, name);
                let shown = relative_display(&path.key, self.root);
                (Key::Path(path.key), shown, None, Some(path.opened))
            };
            // A path that opening cannot place reaches no file that is loading or loaded, even
            // when its key matches one.
            let placed = opened == key_path(&target);
            if placed && let Some(at) = self.stack.iter().position(|(k, _)| *k == target) {
                let mut chain: Vec<String> = self.stack[at..]
                    .iter()
                    .map(|(k, d)| self.error_label(k, d))
                    .collect();
                chain.push(self.error_label(&target, &shown));
                return Err(fail(Refusal::new(
                    Code::ExtendsCycle,
                    ConfigText::ExtendsLoop {
                        chain: chain.join(" -> "),
                    }
                    .to_string(),
                    Some(ConfigPhrase::HelpBreakLoop.text()),
                )));
            }
            // An error names the file as the load opened it, which the key may spell otherwise.
            let pushed = self.record(&target).and(opened.clone());
            if placed && self.apply_cached(&target, key, display).map_err(fail)? {
                continue;
            }
            // From here on a refusal leaves the target recorded but not loaded.
            let fail = |r: Refusal| unloaded(fail(r), pushed.as_ref());
            self.check_fresh(key, display).map_err(fail)?;
            let body = match body {
                Some(b) => b,
                None => self.read_extended(opened.as_deref(), name).map_err(fail)?,
            };
            self.charge_extended(body.len() as u64, key, display)
                .map_err(fail)?;
            self.load_fresh(target, &shown, body)?;
        }
        Ok(())
    }
}

/// `err` with `target` as the file it recorded but did not load. With no target, the message
/// keeps its label and no renderer replaces it.
fn unloaded(mut err: ConfigError, target: Option<&PathBuf>) -> ConfigError {
    if let ConfigError::Rejected(rejected) = &mut err {
        rejected.unloaded = target.cloned();
        if target.is_none() {
            rejected.unloaded_label = None;
        }
    }
    err
}

/// A path for a message: relative to the project root when it sits under it, else
/// `<external>/<file name>`. Unlike [`relative_display`] it never shows the directories
/// above or beside the root. A path that still holds `..` was not placed, so it is external:
/// its spelling does not show where it leads.
fn safe_display(path: &Path, root: &Path) -> String {
    let unplaced = path.components().any(|c| c == Component::ParentDir);
    if let Ok(rel) = path.strip_prefix(root)
        && !unplaced
    {
        return rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
    }
    let name = path
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    format!("<external>/{name}")
}

fn is_plugin_ref(name: &str) -> bool {
    name.contains(':') && !Path::new(name).is_absolute()
}

fn strings(node: Option<&Node>) -> Vec<String> {
    match node.map(|n| &n.value) {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|i| i.as_str().map(str::to_owned))
            .collect(),
        _ => Vec::new(),
    }
}

fn reason(err: &FilesError) -> String {
    match err {
        FilesError::Pattern { source, .. } | FilesError::Set(source) => source.to_string(),
    }
}

fn compile(patterns: &[String], root: &Path) -> Result<Gitignore, String> {
    let mut builder = GitignoreBuilder::new(root);
    for p in patterns {
        builder.add_line(None, p).map_err(|e| e.to_string())?;
    }
    builder.build().map_err(|e| e.to_string())
}

fn check_exclude(tree: &Node, diagnostics: &mut Vec<Diagnostic>) {
    let Some(Node {
        value: Value::Array(items),
        ..
    }) = tree.get("exclude")
    else {
        return;
    };
    for (i, item) in items.iter().enumerate() {
        let Some(pattern) = item.as_str() else {
            continue;
        };
        if let Err(msg) = compile(&[pattern.to_owned()], Path::new("/")) {
            diagnostics.push(Diagnostic {
                code: Code::InvalidValue,
                message: ConfigText::PatternBad { detail: msg }.to_string(),
                label: ConfigPhrase::LabelBadPattern.text(),
                span: item.span.clone(),
                help: None,
                path: vec!["exclude".into(), i.to_string()],
                excerpt: true,
                located: true,
                data: None,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::presets::{PluginFile, Presets};
    use crate::source::Setting;

    /// No plugins behind the loader.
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
    use rstest::rstest;

    #[test]
    fn a_file_extended_many_times_is_read_once() {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        for i in 0..6 {
            let next = format!("d{}.toml", i + 1);
            fs::write(
                root.join(format!("d{i}.toml")),
                format!("schema_version = 3\nextends = [\"{next}\", \"{next}\"]\n"),
            )
            .unwrap();
        }
        fs::write(root.join("d6.toml"), "schema_version = 3\n").unwrap();
        let path = root.join("d0.toml");
        let (config, reads) = load_counted(&path, "d0.toml", &NoPresets).unwrap();
        // 7 files in the graph, 126 applications below the root.
        assert_eq!(reads, 7);
        assert_eq!(config.files.len(), 127);
    }

    #[test]
    fn the_caller_reads_each_extended_file_once_and_can_refuse_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let text = "schema_version = 3\nextends = [\"a.toml\", \"a.toml\"]\n";
        let mut asked = Vec::new();
        let config = load_text_reading(
            &root.join("slopvac.toml"),
            "slopvac.toml",
            text.to_owned(),
            &NoPresets,
            &mut |path: &Path| {
                asked.push(path.to_owned());
                Ok("schema_version = 3\nexclude = [\"x/\"]\n".to_owned())
            },
        )
        .unwrap();
        assert_eq!(asked, [root.join("a.toml")]);
        assert!(config.is_excluded(Path::new("x/a.md")));

        let refused = load_text_reading(
            &root.join("slopvac.toml"),
            "slopvac.toml",
            text.to_owned(),
            &NoPresets,
            &mut |_: &Path| Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied)),
        )
        .unwrap_err();
        let ConfigError::Rejected(rejected) = refused else {
            panic!("{refused:?}");
        };
        assert_eq!(rejected.diagnostics[0].code, Code::Io);
    }

    #[test]
    fn config_text_loads_as_the_file_at_a_path_that_does_not_exist() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("slopvac.toml");
        let config = load_text(
            &path,
            "slopvac.toml",
            "schema_version = 3\nexclude = [\"drafts/\"]\n".to_owned(),
            &NoPresets,
        )
        .unwrap();
        assert_eq!(config.root, fs::canonicalize(dir.path()).unwrap());
        assert!(config.is_excluded(Path::new("drafts/a.md")));
        assert!(!config.is_excluded(Path::new("a.md")));
        assert!(!path.exists());
    }

    #[test]
    fn a_file_sharing_no_prefix_with_the_root_shows_as_external() {
        // Absolute paths on Unix always share `/`, so relative paths stand in for another drive.
        assert_eq!(
            relative_display(Path::new("other/base.toml"), Path::new("proj/dir")),
            "<external>/base.toml"
        );
    }

    #[test]
    fn a_file_sharing_a_prefix_shows_relative_with_parent_segments() {
        assert_eq!(
            relative_display(Path::new("a/shared/base.toml"), Path::new("a/proj")),
            "../shared/base.toml"
        );
    }

    // `Path` parses these prefixes on Windows without touching the filesystem, so no real
    // drive or share is needed.
    #[cfg(windows)]
    #[test]
    fn a_plain_and_a_verbatim_drive_are_one_place() {
        assert_eq!(
            relative_display(
                Path::new(r"C:\w\shared\b.toml"),
                Path::new(r"\\?\c:\w\proj")
            ),
            "../shared/b.toml"
        );
    }

    #[cfg(windows)]
    #[test]
    fn another_drive_shows_as_external() {
        assert_eq!(
            relative_display(Path::new(r"D:\w\b.toml"), Path::new(r"\\?\C:\w\proj")),
            "<external>/b.toml"
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_plain_and_a_verbatim_unc_share_are_one_place_ignoring_case() {
        assert_eq!(
            relative_display(
                Path::new(r"\\SERVER\Share\w\shared\b.toml"),
                Path::new(r"\\?\UNC\server\share\w\proj")
            ),
            "../shared/b.toml"
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_different_unc_share_shows_as_external() {
        assert_eq!(
            relative_display(
                Path::new(r"\\server\other\w\b.toml"),
                Path::new(r"\\?\UNC\server\share\w\proj")
            ),
            "<external>/b.toml"
        );
    }

    #[rstest]
    #[case::parent("../README.md")]
    #[case::deep_parent("../../elsewhere/README.md")]
    #[case::absolute("/elsewhere/README.md")]
    #[case::escapes_mid_path("a/../../README.md")]
    fn a_path_outside_the_root_is_not_excluded(#[case] rel: &str) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("slopvac.toml");
        fs::write(&path, "schema_version = 3\nexclude = [\"*.md\"]\n").unwrap();
        let config = load(&path, &NoPresets).unwrap();
        assert!(config.is_excluded(Path::new("README.md")));
        assert!(!config.is_excluded(Path::new(rel)));
    }

    #[test]
    fn a_path_that_climbs_and_returns_inside_the_root_is_excluded() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("slopvac.toml");
        fs::write(&path, "schema_version = 3\nexclude = [\"*.md\"]\n").unwrap();
        let config = load(&path, &NoPresets).unwrap();
        assert!(config.is_excluded(Path::new("a/../README.md")));
    }

    #[rstest]
    #[case::inside("README.md", true)]
    #[case::parent("../README.md", false)]
    #[case::absolute("/elsewhere/README.md", false)]
    #[case::escapes_mid_path("a/../../README.md", false)]
    #[case::stays_inside("a/../README.md", true)]
    fn a_block_applies_only_to_a_path_under_the_root(#[case] rel: &str, #[case] applies: bool) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("slopvac.toml");
        fs::write(
            &path,
            "schema_version = 3\n[[genres]]\nfiles = [\"*.md\"]\ngenre = \"readme\"\n",
        )
        .unwrap();
        let config = load(&path, &NoPresets).unwrap();
        let block = &config.files.last().unwrap().blocks[0];
        assert_eq!(block.matches(Path::new(rel)), applies);
    }
}
