//! Find the nearest `slopvac.toml` for a directory, once per directory.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use crate::diag::{Code, Diagnostic};
use crate::error::{ConfigError, Rejected};
use crate::load::{LoadedConfig, load_labeled};
use crate::messages::ConfigPhrase;
use crate::presets::Presets;
use crate::tree::{Node, parse_toml};
use crate::version::UpgradeHelp;

/// The config file name. 3.0 reads no other.
pub const FILE_NAME: &str = "slopvac.toml";

/// Finds and loads configs, and remembers the answer for each directory.
pub struct Discovery<'p> {
    presets: &'p dyn Presets,
    found: Mutex<HashMap<PathBuf, Option<PathBuf>>>,
    loaded: Mutex<HashMap<PathBuf, Arc<LoadedConfig>>>,
    /// The configs that discovery found, each with the `exclude` of its enclosing configs.
    enclosed: Mutex<HashMap<PathBuf, Arc<LoadedConfig>>>,
    /// The loads that failed, by config path, so a rejected config and its `extends` chain are
    /// read once per run however many documents sit under it.
    failed: Mutex<HashMap<PathBuf, ConfigError>>,
    /// The directories whose walk met a 2.x config, with the refusal, so every document below
    /// one is refused without reading the 2.x file again.
    legacy: Mutex<HashMap<PathBuf, ConfigError>>,
    upgrade: UpgradeHelp,
    /// The canonical home directory, where every walk ends after checking it.
    home: Option<PathBuf>,
}

impl<'p> Discovery<'p> {
    /// A discovery that reads plugin-supplied layers from `presets`.
    #[must_use]
    pub fn new(presets: &'p dyn Presets) -> Self {
        Self {
            presets,
            found: Mutex::default(),
            loaded: Mutex::default(),
            enclosed: Mutex::default(),
            failed: Mutex::default(),
            legacy: Mutex::default(),
            upgrade: UpgradeHelp::default(),
            home: home_ceiling(),
        }
    }

    /// This discovery with `upgrade` as the help of a `schema_version` above the supported one.
    #[must_use]
    pub fn with_upgrade(mut self, upgrade: UpgradeHelp) -> Self {
        self.upgrade = upgrade;
        self
    }

    /// The config that applies to files in `dir`, or `None` when no config is on the path.
    ///
    /// The walk starts in `dir` and goes up one directory at a time. It checks a directory for
    /// `slopvac.toml`, then ends if that directory is a ceiling: it holds `.git`, as a directory
    /// or a file, or it is the home directory. A 2.x config met on the way is an error.
    pub fn nearest(&self, dir: &Path) -> Result<Option<Arc<LoadedConfig>>, ConfigError> {
        let dir =
            fs::canonicalize(dir).map_err(|source| ConfigError::io(dir_label(dir), source))?;
        let Some(path) = self.find(&dir)? else {
            return Ok(None);
        };
        let label = path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        let config = self.load_cached(path.clone(), &label)?;
        if let Some(wrapped) = lock(&self.enclosed).get(&path) {
            return Ok(Some(Arc::clone(wrapped)));
        }
        // The `exclude` of every enclosing config reaches this config's files. An enclosing
        // config that fails to load has no known `exclude`, so it adds none, and the configs
        // above it still add theirs.
        let outer = self.enclosing_chain(&path);
        let wrapped = if outer.is_empty() {
            config
        } else {
            let mut wrapped = config.as_ref().clone();
            for enclosing in &outer {
                wrapped = wrapped.with_enclosing(enclosing);
            }
            Arc::new(wrapped)
        };
        lock(&self.enclosed).insert(path, Arc::clone(&wrapped));
        Ok(Some(wrapped))
    }

    /// The configs that enclose the config file at `nearest`, nearest first, each as loaded,
    /// without the `exclude` of the configs above it. The walk goes up to the ceiling that the
    /// walk to `nearest` ends at. A config that fails to load is left out and the walk goes on
    /// above it; a 2.x config met on the way ends it.
    fn enclosing_chain(&self, nearest: &Path) -> Vec<Arc<LoadedConfig>> {
        let mut chain = Vec::new();
        let mut current = nearest.to_path_buf();
        while let Some(dir) = current.parent() {
            if self.is_ceiling(dir) {
                break;
            }
            let Some(Ok(Some(next))) = dir.parent().map(|outer| self.find(outer)) else {
                break;
            };
            let label = next
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            if let Ok(config) = self.load_cached(next.clone(), &label) {
                chain.push(config);
            }
            current = next;
        }
        chain
    }

    /// The `exclude` pattern of a config that encloses the config file at `nearest` and covers
    /// `document`, an absolute path, or `None` when none does. It decides the files of a
    /// `nearest` that fails to load, whose own `exclude` is unknown: each config above it is
    /// asked, nearest first, past any that fails to load too.
    #[must_use]
    pub fn enclosing_excluded_by(&self, nearest: &Path, document: &Path) -> Option<String> {
        self.enclosing_chain(nearest).iter().find_map(|config| {
            let rel = document.strip_prefix(&config.root).ok()?;
            config.excluded_by(rel)
        })
    }

    /// The path of the config that applies to files in `dir`, found as [`Discovery::nearest`]
    /// finds it but not loaded.
    pub fn nearest_path(&self, dir: &Path) -> Result<Option<PathBuf>, ConfigError> {
        let dir =
            fs::canonicalize(dir).map_err(|source| ConfigError::io(dir_label(dir), source))?;
        self.find(&dir)
    }

    /// Whether the walk ends at `dir`, a canonical directory.
    fn is_ceiling(&self, dir: &Path) -> bool {
        is_ceiling(dir, self.home.as_deref())
    }

    /// Load the config at `path` and apply it to every file, as `--config` does.
    pub fn explicit(&self, path: &Path) -> Result<Arc<LoadedConfig>, ConfigError> {
        self.explicit_in(Path::new(""), path)
    }

    /// Like [`Discovery::explicit`] for a `--config` value `given` relative to `cwd`. Errors
    /// name the path as given, not the joined absolute path, except when the file itself is
    /// rejected and it resolves outside `cwd`: that error names it `<external>/<file name>`,
    /// as every other config failure does (policies.md, section 1.7).
    pub fn explicit_in(&self, cwd: &Path, given: &Path) -> Result<Arc<LoadedConfig>, ConfigError> {
        let label = given.display().to_string();
        let abs =
            fs::canonicalize(cwd.join(given)).map_err(|source| ConfigError::io(&label, source))?;
        self.load_cached(abs.clone(), &label)
            .map_err(|error| physical_label(error, &abs, cwd))
    }

    fn load_cached(&self, path: PathBuf, label: &str) -> Result<Arc<LoadedConfig>, ConfigError> {
        if let Some(hit) = lock(&self.loaded).get(&path) {
            return Ok(Arc::clone(hit));
        }
        if let Some(error) = lock(&self.failed).get(&path) {
            return Err(duplicate(error));
        }
        let config = match load_labeled(&path, label, self.presets) {
            Ok(config) => Arc::new(config),
            Err(error) => {
                let error = self.upgrade.apply(error);
                lock(&self.failed).insert(path, duplicate(&error));
                return Err(error);
            }
        };
        lock(&self.loaded).insert(path, Arc::clone(&config));
        Ok(config)
    }

    fn find(&self, start: &Path) -> Result<Option<PathBuf>, ConfigError> {
        let mut visited = Vec::new();
        let mut cur = Some(start);
        let mut result = None;
        while let Some(dir) = cur {
            if let Some(hit) = lock(&self.found).get(dir) {
                result.clone_from(hit);
                break;
            }
            if let Some(error) = lock(&self.legacy).get(dir) {
                return Err(duplicate(error));
            }
            visited.push(dir.to_path_buf());
            let candidate = dir.join(FILE_NAME);
            if candidate.is_file() {
                result = Some(candidate);
                break;
            }
            if let Err(error) = reject_legacy(dir) {
                let mut legacy = lock(&self.legacy);
                for v in visited {
                    legacy.insert(v, duplicate(&error));
                }
                return Err(error);
            }
            if self.is_ceiling(dir) {
                break;
            }
            cur = dir.parent();
        }
        let mut found = lock(&self.found);
        for v in visited {
            found.insert(v, result.clone());
        }
        Ok(result)
    }
}

/// The canonical home directory, where every config walk ends after checking it. `None` when
/// `HOME` is unset, empty, relative or does not resolve: a relative value would resolve against
/// the process cwd, so the same operand could stop at different directories in two invocations,
/// and an empty or unset one names no directory, so the account home is no fallback
/// (`docs/contract/config.md`, section 2).
#[must_use]
pub fn home_ceiling() -> Option<PathBuf> {
    resolve_home(std::env::var_os("HOME"))
}

/// Whether the walk up for a config ends at `dir`, with `home` as [`home_ceiling`] gives it
/// (config.md, section 2, rule 3).
pub(crate) fn is_ceiling(dir: &Path, home: Option<&Path>) -> bool {
    dir.join(".git").exists() || home == Some(dir)
}

/// The canonical form of the explicit `HOME` value `value`, or `None` when it is no ceiling.
fn resolve_home(value: Option<std::ffi::OsString>) -> Option<PathBuf> {
    let home = PathBuf::from(value.filter(|v| !v.is_empty())?);
    if !home.is_absolute() {
        return None;
    }
    #[expect(
        clippy::manual_ok_err,
        reason = "the failure arm is explicit: an unresolvable home is no ceiling, by design"
    )]
    let resolved = match fs::canonicalize(&home) {
        Ok(canonical) => Some(canonical),
        // A home that does not resolve holds no directory that a walk reaches, as every walk
        // starts from a canonical path, so there is no ceiling to end at.
        Err(_) => None,
    };
    resolved
}

/// How an error names the directory `dir` that a walk starts in. A caller whose working
/// directory was removed has no path for it and passes the empty path, which an error names
/// `.`: a label is a path the message shows, and a caller that redacts it finds it whole.
fn dir_label(dir: &Path) -> String {
    if dir.as_os_str().is_empty() {
        ".".to_owned()
    } else {
        dir.display().to_string()
    }
}

/// A copy of `error` for the cache of failed loads. An I/O error keeps its kind and OS code,
/// which is all its message and cause use.
fn duplicate(error: &ConfigError) -> ConfigError {
    match error {
        ConfigError::Io { path, source, file } => ConfigError::Io {
            path: path.clone(),
            source: source.raw_os_error().map_or_else(
                || std::io::Error::from(source.kind()),
                std::io::Error::from_raw_os_error,
            ),
            file: file.clone(),
        },
        ConfigError::TooLarge { path, cap, file } => ConfigError::TooLarge {
            path: path.clone(),
            cap: *cap,
            file: file.clone(),
        },
        ConfigError::Rejected(rejected) => ConfigError::Rejected(rejected.clone()),
    }
}

/// `error` with the label of the refused `--config` file `abs` set to `<external>/<file name>`
/// when the file lies outside the physical `cwd`, so a name that goes through `link/..` shows the
/// file it opened (policies.md, section 1.7). A file below `cwd` keeps the label it was given.
/// `abs` is the path the load used; it is not resolved again. Errors about other files, and any
/// error when `cwd` cannot be resolved, keep their own label.
fn physical_label(mut error: ConfigError, abs: &Path, cwd: &Path) -> ConfigError {
    if let ConfigError::Rejected(rejected) = &mut error
        && rejected.path.as_deref() == Some(abs)
        && let Some(root) = slopvac_fs::resolve_physical(cwd)
        && !abs.starts_with(&root)
    {
        rejected.file = slopvac_fs::display_external(abs);
    }
    error
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A `.slopvac.toml` file or a `[tool.slopvac]` table in `dir` is a 2.x config.
fn reject_legacy(dir: &Path) -> Result<(), ConfigError> {
    let dotfile = dir.join(".slopvac.toml");
    if dotfile.is_file() {
        let text = read(&dotfile)?;
        return Err(legacy(
            dotfile.clone(),
            ".slopvac.toml",
            text.clone(),
            0..text.find('\n').unwrap_or(text.len()),
            ConfigPhrase::LegacyDotfile,
        ));
    }
    let pyproject = dir.join("pyproject.toml");
    if pyproject.is_file() {
        let text = read(&pyproject)?;
        match parse_toml(&text) {
            Ok(root) => {
                if let Some(span) = tool_slopvac_span(&root) {
                    return Err(legacy(
                        pyproject.clone(),
                        "pyproject.toml",
                        text,
                        span,
                        ConfigPhrase::LegacyPyproject,
                    ));
                }
            }
            // A parser that failed cannot say whether the file holds a 2.x config, so the
            // refusal is `config-parse`. Malformed TOML is not ours and is ignored.
            Err(e) if e.parser_failure => {
                return Err(ConfigError::Rejected(Box::new(Rejected {
                    file: "pyproject.toml".to_owned(),
                    reads: vec![pyproject.clone()],
                    unloaded: None,
                    unloaded_label: None,
                    path: Some(pyproject),
                    text,
                    diagnostics: vec![crate::load::parse_diagnostic(e)],
                })));
            }
            Err(_) => {}
        }
    }
    Ok(())
}

/// Whether `text`, the content of a `pyproject.toml`, makes discovery stop at its directory
/// when the directory holds no `slopvac.toml`: it has a `[tool.slopvac]` table, a 2.x config,
/// or the parser failed on it, so whether it has one is unknown. Malformed TOML is not ours
/// and does not stop discovery. A `pyproject.toml` that cannot be read stops it too; that is
/// the caller's to decide, since only the caller reads the file.
#[must_use]
pub fn pyproject_stops_discovery(text: &str) -> bool {
    match parse_toml(text) {
        Ok(root) => tool_slopvac_span(&root).is_some(),
        Err(e) => e.parser_failure,
    }
}

fn tool_slopvac_span(root: &Node) -> Option<std::ops::Range<usize>> {
    root.get("tool")?
        .entry("slopvac")
        .map(|e| e.key_span.clone())
}

fn read(path: &Path) -> Result<String, ConfigError> {
    let label = path
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    ConfigError::read_config(path, &label)
}

fn legacy(
    path: PathBuf,
    file: &str,
    text: String,
    span: std::ops::Range<usize>,
    message: ConfigPhrase,
) -> ConfigError {
    ConfigError::Rejected(Box::new(Rejected {
        file: file.to_owned(),
        reads: vec![path.clone()],
        unloaded: None,
        unloaded_label: None,
        path: Some(path),
        text,
        diagnostics: vec![Diagnostic {
            code: Code::LegacyVersion,
            message: message.text(),
            label: ConfigPhrase::LabelOnlyToml.text(),
            span,
            help: Some(ConfigPhrase::HelpMigrate.text()),
            path: Vec::new(),
            excerpt: true,
            located: true,
            data: None,
        }],
    }))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
mod tests {
    #[test]
    fn a_pyproject_stops_discovery_only_with_a_tool_slopvac_table() {
        use super::pyproject_stops_discovery as stops;
        assert!(stops("[tool.slopvac]\nprofile = \"strict\"\n"));
        assert!(!stops("[tool.black]\nline-length = 88\n"));
        assert!(!stops("[tool.slopvac\n"));
    }

    #[test]
    fn an_unset_empty_or_relative_home_is_no_ceiling() {
        use std::ffi::OsString;
        assert_eq!(resolve_home(None), None);
        assert_eq!(resolve_home(Some(OsString::new())), None);
        assert_eq!(resolve_home(Some(OsString::from("relative/home"))), None);
    }

    #[test]
    fn an_absolute_home_resolves_to_its_canonical_form_and_a_missing_one_to_none() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        fs::create_dir(&home).unwrap();
        let given = home.join("..").join("home");
        assert_eq!(
            resolve_home(Some(given.into_os_string())),
            Some(fs::canonicalize(&home).unwrap())
        );
        let missing = dir.path().join("missing");
        assert_eq!(resolve_home(Some(missing.into_os_string())), None);
    }

    use super::*;
    use crate::presets::PluginFile;
    use crate::source::Setting;

    /// No plugins behind the discovery.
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

    fn pyproject(text: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("pyproject.toml"), text).unwrap();
        dir
    }

    /// A parser that fails on `pyproject.toml` cannot say whether it holds a 2.x config, so
    /// discovery refuses with `config-parse` naming that file and does not go on.
    #[test]
    fn a_contained_parser_failure_on_pyproject_is_config_parse() {
        let dir = pyproject("[project]\nname = \"x\"\n");
        crate::contain::inject_panic();

        let error = Discovery::new(&NoPresets).nearest(dir.path()).unwrap_err();

        assert_eq!(error.code(), Code::Parse);
        let ConfigError::Rejected(rejected) = &error else {
            panic!("not a rejection: {error:?}");
        };
        assert_eq!(rejected.file, "pyproject.toml");
    }

    /// Malformed TOML is not a 2.x config and is ignored, so a parent config still resolves.
    #[test]
    fn a_malformed_pyproject_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(FILE_NAME), "schema_version = 3\n").unwrap();
        let child = dir.path().join("child");
        fs::create_dir(&child).unwrap();
        fs::write(child.join("pyproject.toml"), "[project\nname = \n").unwrap();

        let found = Discovery::new(&NoPresets).nearest(&child).unwrap();

        assert!(found.is_some(), "the parent config did not resolve");
    }
}
