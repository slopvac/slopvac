//! The language server's view of the project: the settings of each open document, and the
//! reload when a config file changes.
//!
//! A document gets the settings `slopvac lint` would give it: the nearest `slopvac.toml`
//! of its directory, with the `[[overrides]]` and `[[genres]]` blocks that match its path
//! (see [`crate::engine::settings_for`]). A buffer with no config on its path gets the core
//! defaults, as a file does in a lint run. One engine serves every document whose settings
//! are equal.
//!
//! The rules are those of a lint run in the project root: the core rules, the term-casing rules
//! and the rules of the synced plugins that the project config lists.
//!
//! A reload throws away every loaded config, plugin and engine, reads the project config and the
//! plugin lock again and reports what it found. A config or a plugin that cannot be loaded leaves
//! no document looking checked: every document is reported as not linted, with the error as the
//! reason, until a later reload succeeds. The earlier settings are not kept, because a result
//! computed from them would pass for a result of the config on disk.
//!
//! Every load counts an epoch. Work that began under an earlier epoch (a config read, an
//! engine build) may finish after a reload, and its result must not enter the caches of the
//! new one, so each insert names the epoch it began under and is dropped when that is no
//! longer current.
//!
//! The caches hold at most [`MAX_CONFIGS`] directories and [`MAX_ENGINES`] engines. A full
//! cache drops its least recently used entry before a new key goes in. Every entry can be built again from disk,
//! and a lint that holds an engine keeps it alive through its `Arc`.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use slopvac_config::frontmatter::Policy;
use slopvac_config::{ConfigError, Discovery, LoadedConfig};
use slopvac_engine::{Input, Preparsed};
use slopvac_lsp::{
    Check, ConfigFailure, EngineLinter, LintError, Linted, Linter, Problem, Reloaded, Server,
};
use slopvac_model::{BomMode, ConfigSource, GenreResult, Notice, RuleId};

use crate::bounded::Bounded;
use crate::engine::{
    config_error, declared_genre, probe_settings, read_block_under, rel_text, rst_roots,
    settings_for,
};
use crate::errors::CliError;
use crate::lint_settings::{self, DocumentBlocks, DocumentLayers, Located, Overrides};
use crate::lint_terms;
use crate::rule_catalog::{Catalog, Purpose, RunPlugins};
use slopvac_terms::TermsFile;

/// How many directories the config cache holds.
const MAX_CONFIGS: usize = 256;
/// How many engines the engine cache holds. An engine owns its compiled rule sets, so this
/// is the smaller bound.
const MAX_ENGINES: usize = 16;

/// What the language server needs from the project: the linter, the config warnings and the
/// extra checks it runs next to the engine. Term casing comes from the engine.
pub(crate) struct ProjectServer {
    /// Lints each document with its own settings, and reloads on request.
    pub linter: ProjectLinter,
    /// Warnings about the config.
    pub notices: Vec<Notice>,
    /// Why the project config could not be loaded at startup.
    pub failure: Option<ConfigFailure>,
    /// Front-matter validation.
    pub checks: Vec<Arc<dyn Check>>,
}

impl ProjectServer {
    /// The language server over this project.
    pub(crate) fn into_server(self) -> Server {
        let server = self
            .checks
            .into_iter()
            .fold(Server::new(Arc::new(self.linter)), Server::with_check)
            .with_startup_notices(self.notices);
        match self.failure {
            Some(failure) => server.with_startup_failure(failure),
            None => server,
        }
    }
}

/// Why the project config could not be loaded, with where to show it.
struct LoadFailure {
    error: CliError,
    /// Absolute path of the file that failed.
    path: PathBuf,
    /// The text of that file and the byte offset of the error in it.
    position: Option<(String, usize)>,
}

impl LoadFailure {
    /// The failure as the language server shows it on the file that failed.
    fn shown(self) -> ConfigFailure {
        let shown = ConfigFailure::new(self.error.code, self.error.message, self.path);
        match self.position {
            Some((text, offset)) => shown.at_offset(text, offset),
            None => shown,
        }
    }
}

/// What a probe engine is built for: a config root and the RST roots of the buffer.
type ProbeKey = (PathBuf, Vec<PathBuf>);

/// What a successful load of the project holds.
struct Ready {
    catalog: Catalog,
    /// The nearest config of each directory, as `slopvac lint` finds it.
    configs: Bounded<PathBuf, Option<Arc<LoadedConfig>>>,
    /// One engine for each distinct settings set and set of RST roots.
    engines: Bounded<String, Arc<EngineLinter>>,
    /// One engine for each config root and set of RST roots, built from the settings before
    /// any genre layer. It reads a buffer and chooses its genre, which the settings of the
    /// buffer then follow.
    probes: Box<Bounded<ProbeKey, Arc<EngineLinter>>>,
    /// The warnings shown so far, so a config that several directories share warns once.
    notified: HashSet<(String, String)>,
    /// Warnings from configs that linting found, not yet handed to the server.
    pending: Vec<Notice>,
}

/// The result of the last load. A reload replaces all of it.
enum State {
    /// The project config could not be loaded. The text says why.
    Failed(String),
    /// Boxed, because a loaded project is far larger than the failure text.
    Ready(Box<Ready>),
}

struct Loaded {
    /// Counts loads. Work that began under another value is stale.
    epoch: u64,
    /// Every config file the active configs read or tried to read, and the plugin lock of the
    /// project config, absolute and normalised: the files to watch.
    dependencies: BTreeSet<PathBuf>,
    state: State,
}

/// A point in a lookup that a test can pause at, to interleave a reload there.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// A config was read from disk and is not in the cache yet.
    ConfigRead,
    /// An engine was built and is not in the cache yet.
    EngineBuilt,
}

#[cfg(test)]
type Pause = Arc<dyn Fn(Stage) + Send + Sync>;

struct Project {
    root: PathBuf,
    loaded: Mutex<Loaded>,
    #[cfg(test)]
    pause: Mutex<Option<Pause>>,
    /// The RST options that tests give every engine of the project.
    #[cfg(test)]
    rst: Mutex<Option<slopvac_engine::rst::RstOptions>>,
}

/// A document's engine and what the engine needs to know about its place in the project.
struct Resolved {
    engine: Arc<EngineLinter>,
    relative: Option<String>,
    genre: Option<String>,
    /// The read of the buffer that the genre choice made, handed on so the lint does not read
    /// the buffer again. `None` when that read failed, or was an RST read whose converter
    /// failed: the lint then reads the buffer again, with an engine that may find the converter.
    preparsed: Option<Preparsed>,
}

/// The genre chosen for a buffer and the read of the buffer that chose it.
struct Detected {
    genre: Option<GenreResult>,
    preparsed: Option<Preparsed>,
}

/// [`Linter`] over the whole project: it picks the engine of each document.
pub(crate) struct ProjectLinter {
    project: Arc<Project>,
}

/// Front-matter validation under the config of each document.
struct ProjectCheck {
    project: Arc<Project>,
}

/// The language server's linter for the project config found from `root`: the shipped
/// rules, the term-casing pack, the synced plugins the config lists, the settings, the
/// project's terms files and the blocklists, built the same way `slopvac lint` builds an
/// engine. The notices are the warnings about the config, which the language server shows to
/// the client. A config or a plugin that fails to load is the failure the server shows, and
/// every document reads as not linted until a reload succeeds.
pub(crate) fn project_linter(root: &Path) -> ProjectServer {
    let project = Arc::new(Project {
        root: root.to_path_buf(),
        loaded: Mutex::new(Loaded {
            epoch: 0,
            dependencies: BTreeSet::new(),
            // Replaced by the load below.
            state: State::Failed(String::new()),
        }),
        #[cfg(test)]
        pause: Mutex::new(None),
        #[cfg(test)]
        rst: Mutex::new(None),
    });
    let (notices, failure) = match project.load(&[]) {
        Ok(notices) => (notices, None),
        Err(failure) => (Vec::new(), Some((*failure).shown())),
    };
    ProjectServer {
        linter: ProjectLinter {
            project: Arc::clone(&project),
        },
        notices,
        failure,
        checks: vec![Arc::new(ProjectCheck { project })],
    }
}

/// The nearest config of `dir`, found again from disk.
fn nearest(dir: &Path) -> Result<Option<Arc<LoadedConfig>>, ConfigError> {
    Discovery::new(lint_settings::presets()).nearest(dir)
}

/// The text of the config file at `path` and the byte offset of `source` in it. `None` when
/// the source has no line, or the file cannot be read again.
fn source_position(path: &Path, source: &ConfigSource) -> Option<(String, usize)> {
    let (line, column) = (source.line?.get(), source.column?.get());
    let text = slopvac_fs::read_capped_regular_to_string(
        path,
        slopvac_config::MAX_CONFIG_BYTES,
        slopvac_fs::ReadOptions::new(),
    )
    .ok()?;
    let start: usize = text
        .split_inclusive('\n')
        .take(line.saturating_sub(1))
        .map(str::len)
        .sum();
    let rest = text.get(start..)?;
    let offset = start
        + rest
            .char_indices()
            .nth(column.saturating_sub(1))
            .map_or(rest.len(), |(at, _)| at);
    Some((text, offset))
}

/// Add `files` to the set of files to watch, each under the name the config gave it and, when
/// that is a link, under the name of the file it points to as well: an editor reports a change
/// under either. A file that does not exist yet has no other name.
fn watch_all(watched: &mut BTreeSet<PathBuf>, files: &[PathBuf]) {
    for file in files {
        watched.insert(file.clone());
        if let Ok(real) = std::fs::canonicalize(file) {
            watched.insert(real);
        }
    }
}

fn notice_key(notice: &Notice) -> (String, String) {
    (notice.code.to_string(), notice.message.as_str().to_owned())
}

impl Project {
    fn loaded(&self) -> MutexGuard<'_, Loaded> {
        self.loaded.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The state, when no load has replaced it since `epoch`.
    fn current(&self, epoch: u64) -> Option<MutexGuard<'_, Loaded>> {
        let loaded = self.loaded();
        (loaded.epoch == epoch).then_some(loaded)
    }

    /// `engine` told where the project is. A test gives the engine its RST options first.
    #[cfg(test)]
    fn rooted(
        &self,
        engine: slopvac_engine::Engine,
        roots: Vec<PathBuf>,
    ) -> slopvac_engine::Engine {
        let options = self.rst.lock().unwrap().clone();
        match options {
            Some(options) => engine.with_rst(options),
            None => engine,
        }
        .with_project_roots(roots)
    }

    /// `engine` told where the project is.
    #[cfg(not(test))]
    #[expect(clippy::unused_self, reason = "the test build reads the project")]
    fn rooted(
        &self,
        engine: slopvac_engine::Engine,
        roots: Vec<PathBuf>,
    ) -> slopvac_engine::Engine {
        engine.with_project_roots(roots)
    }

    #[cfg(test)]
    fn paused_at(&self, stage: Stage) {
        let hook = self
            .pause
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(hook) = hook {
            hook(stage);
        }
    }

    /// Replace everything with a fresh read of the project config. `open` holds the paths of
    /// the documents open now: the config of each one's folder is checked as well, so a break
    /// in one of them fails the reload. The folders come from the open documents each time, so
    /// a failed reload or a full cache forgets none, and a closed document leaves none behind.
    fn load(&self, open: &[String]) -> Result<Vec<Notice>, Box<LoadFailure>> {
        let mut dependencies = BTreeSet::new();
        let active: BTreeSet<PathBuf> = open
            .iter()
            .map(|path| self.locate(Path::new(path)).1)
            .collect();
        let result = self.read(&mut dependencies, &active);
        let mut loaded = self.loaded();
        let epoch = loaded.epoch + 1;
        match result {
            Ok((ready, notices)) => {
                *loaded = Loaded {
                    epoch,
                    dependencies,
                    state: State::Ready(Box::new(ready)),
                };
                Ok(notices)
            }
            Err(failure) => {
                *loaded = Loaded {
                    epoch,
                    dependencies,
                    state: State::Failed(failure.error.message.clone()),
                };
                Err(failure)
            }
        }
    }

    fn read(
        &self,
        dependencies: &mut BTreeSet<PathBuf>,
        active: &BTreeSet<PathBuf>,
    ) -> Result<(Ready, Vec<Notice>), Box<LoadFailure>> {
        let config = nearest(&self.root).map_err(|e| {
            watch_all(dependencies, e.dependencies());
            Box::new(self.failure_of(&e))
        })?;
        let fallback = |error: CliError| {
            Box::new(LoadFailure {
                error,
                path: self.plugins_file(config.as_deref()),
                position: None,
            })
        };
        if let Some(config) = &config {
            watch_all(dependencies, config.dependencies());
            // The lock pins the plugins the config lists, so a change to it loads them again.
            watch_all(
                dependencies,
                &[config.root.join(slopvac_plugins::update::LOCK_PATH)],
            );
        }
        // The plugins of the project config, loaded through the lock, the store and the trust
        // answers that `slopvac lint` reads (config.md, section 1.3.1).
        // The language server ignores `[hooks]` in 3.0 and says so once per workspace
        // (config.md, section 1.3.4).
        let plugins = RunPlugins::of(config.as_deref()).map_err(fallback)?;
        let names_hooks = plugins.has_hooks();
        let plugins = plugins.without_hooks();
        let catalog = Catalog::load_with(
            &plugins,
            &lint_settings::declared_contexts(),
            Purpose::Match,
        )
        .map_err(fallback)?;
        let mut notices = match &config {
            Some(config) => lint_settings::validate_located(config, &catalog)
                .map_err(|located| Box::new(self.located_failure(config, *located)))?,
            None => Vec::new(),
        };
        if names_hooks
            && let Ok(message) = slopvac_model::NoticeMessage::try_from_catalog(
                &crate::rule_catalog::messages::RuleCatalogNotice::HooksNotInLsp,
            )
        {
            notices.push(Notice::from_catalog(
                slopvac_model::NoticeLevel::Info,
                message,
            ));
        }
        let mut ready = Ready {
            catalog,
            configs: Bounded::new(MAX_CONFIGS),
            engines: Bounded::new(MAX_ENGINES),
            probes: Box::new(Bounded::new(MAX_CONFIGS)),
            notified: notices.iter().map(notice_key).collect(),
            pending: Vec::new(),
        };
        ready.configs.insert(self.root.clone(), config);
        let discovery = Discovery::new(lint_settings::presets());
        for dir in active.iter().filter(|dir| **dir != self.root) {
            let found = match discovery.nearest(dir) {
                Ok(found) => found,
                // The folder is gone, and so is whatever was open in it.
                Err(ConfigError::Io { file: None, .. }) => continue,
                Err(error) => {
                    watch_all(dependencies, error.dependencies());
                    return Err(Box::new(self.failure_of(&error)));
                }
            };
            if let Some(config) = &found {
                watch_all(dependencies, config.dependencies());
                let fresh = lint_settings::validate_located(config, &ready.catalog)
                    .map_err(|located| Box::new(self.located_failure(config, *located)))?;
                for notice in fresh {
                    if ready.notified.insert(notice_key(&notice)) {
                        notices.push(notice);
                    }
                }
            }
            ready.configs.insert(dir.clone(), found);
        }
        Ok((ready, notices))
    }

    /// Where a refused plugin load shows: on the file that sets `plugins`, which can be one
    /// that the nearest config extends. `RunPlugins::of` reads the list from the same file.
    /// Otherwise it shows on the nearest config, which can sit above the directory the
    /// server started in. The last fallback is `slopvac.toml` in that directory.
    fn plugins_file(&self, config: Option<&LoadedConfig>) -> PathBuf {
        let Some(config) = config else {
            return self.root.join("slopvac.toml");
        };
        config
            .project_setting(&["plugins"])
            .and_then(|s| s.source.file.as_deref())
            .map(|file| slopvac_fs::lexical_normalize(&config.root.join(file)))
            .or_else(|| config.dependencies().first().cloned())
            .unwrap_or_else(|| self.root.join("slopvac.toml"))
    }

    /// Where a validation failure shows: on the file its key is in, at the key.
    fn located_failure(&self, config: &LoadedConfig, located: Located) -> LoadFailure {
        let own = config
            .dependencies()
            .first()
            .cloned()
            .unwrap_or_else(|| self.root.join("slopvac.toml"));
        let (path, position) = match &located.source {
            Some(source) => {
                let path = source.file.as_ref().map_or(own, |file| {
                    slopvac_fs::lexical_normalize(&config.root.join(file))
                });
                let position = source_position(&path, source);
                (path, position)
            }
            None => (own, None),
        };
        LoadFailure {
            error: located.error,
            path,
            position,
        }
    }

    /// Where a config error shows: on the file it is about, which sits outside the project
    /// when an `extends` entry leads there, at the position the error names.
    fn failure_of(&self, err: &ConfigError) -> LoadFailure {
        let position = match err {
            ConfigError::Rejected(rejected) => rejected
                .diagnostics
                .first()
                .filter(|d| d.located)
                .map(|d| (rejected.text.clone(), d.span.start)),
            ConfigError::Io { .. } | ConfigError::TooLarge { .. } => None,
        };
        LoadFailure {
            error: config_error(err, &self.root),
            path: err
                .source_file()
                .map_or_else(|| self.root.join("slopvac.toml"), Path::to_path_buf),
            position,
        }
    }

    /// The config that applies to the files in `dir`: the nearest one, else none, so a buffer
    /// with no config on its path gets the core defaults, as a file does in a lint run.
    fn config_in(&self, dir: &Path, epoch: u64) -> Result<Option<Arc<LoadedConfig>>, CliError> {
        if let State::Ready(ready) = &self.loaded().state
            && let Some(found) = ready.configs.get(dir)
        {
            return Ok(found.clone());
        }
        let found = nearest(dir);
        #[cfg(test)]
        self.paused_at(Stage::ConfigRead);
        let Some(mut loaded) = self.current(epoch) else {
            // A reload ran meanwhile. The answer is for the old config: use it, keep nothing.
            return found.map_err(|e| config_error(&e, &self.root));
        };
        let loaded = &mut *loaded;
        match found {
            Ok(config) => {
                if let Some(config) = &config {
                    watch_all(&mut loaded.dependencies, config.dependencies());
                }
                let State::Ready(ready) = &mut loaded.state else {
                    return Ok(config);
                };
                // The same checks `slopvac lint` runs on each config it loads.
                if let Some(config) = &config {
                    for notice in lint_settings::validate(config, &ready.catalog)? {
                        if ready.notified.insert(notice_key(&notice)) {
                            ready.pending.push(notice);
                        }
                    }
                }
                ready.configs.insert(dir.to_path_buf(), config.clone());
                Ok(config)
            }
            Err(error) => {
                watch_all(&mut loaded.dependencies, error.dependencies());
                Err(config_error(&error, &self.root))
            }
        }
    }

    /// Where the document at `path` sits: its canonical path, link resolved, and the directory
    /// the config search starts in. A buffer that was never saved has no file, and its folder
    /// may not exist either, but its path still selects the `[[overrides]]` and `[[genres]]`
    /// blocks: the search then starts in the nearest directory above it that exists. Outside
    /// any existing directory, the project root stands in.
    fn locate(&self, path: &Path) -> (PathBuf, PathBuf) {
        // `slopvac lint` resolves a file that exists before it looks for its config, so a
        // link takes the settings of the file it points to.
        if let Ok(real) = std::fs::canonicalize(path)
            && let Some(dir) = real.parent()
        {
            let dir = dir.to_path_buf();
            return (real, dir);
        }
        for ancestor in path.ancestors().skip(1) {
            if let Ok(real) = std::fs::canonicalize(ancestor)
                && let Ok(tail) = path.strip_prefix(ancestor)
            {
                return (real.join(tail), real);
            }
        }
        (path.to_path_buf(), self.root.clone())
    }

    /// The directories an RST interpreter is never taken from, for the buffer at `path`, which
    /// `locate` placed in `dir`: the directory the server runs in, `dir` and the repository
    /// root above it, as `slopvac lint` sets them for a file, and the directory that holds
    /// `path` as it was opened, with every repository above it. A buffer opened through a
    /// symlink has a repository on each side of the link, and each one outside the server's
    /// directory is untrusted code: a `python` it ships on `PATH` must not run. A link in a
    /// directory of the path can itself look like a repository, so the opened side counts
    /// every `.git` above it, not only the nearest.
    fn rst_roots(&self, path: &Path, dir: &Path) -> Vec<PathBuf> {
        let mut starts = vec![dir.to_path_buf()];
        if let Some(parent) = path.parent() {
            let opened = self.root.join(parent);
            starts.extend(
                opened
                    .ancestors()
                    .filter(|d| d.join(".git").exists())
                    .map(Path::to_path_buf),
            );
            starts.push(opened);
        }
        rst_roots(&self.root, starts)
    }

    /// The epoch of the loaded project, or why the project cannot lint.
    fn epoch(&self) -> Result<u64, LintError> {
        let loaded = self.loaded();
        match &loaded.state {
            State::Failed(why) => Err(LintError(why.clone())),
            State::Ready(_) => Ok(loaded.epoch),
        }
    }

    /// The engine, relative path and genre of the document at `path`.
    fn resolve(&self, path: &str, text: &str) -> Result<Resolved, LintError> {
        let epoch = self.epoch()?;
        self.resolve_settings(path, text, epoch)
    }

    /// The genre that the engine of `config` chooses for the buffer at `path`, which the
    /// settings of the buffer then follow. The probe engine reads the buffer with its own RST
    /// adapter, which is the parse the lint of the buffer needs, under the buffer's `roots`:
    /// the read comes back with the genre, so the lint reuses it.
    fn detected_genre(
        &self,
        epoch: u64,
        path: &str,
        text: &str,
        config: &LoadedConfig,
        rel: &Path,
        roots: &[PathBuf],
    ) -> Detected {
        let none = Detected {
            genre: None,
            preparsed: None,
        };
        let kind = slopvac_lsp::buffer_kind(path);
        let Some(probe) = self.probe(epoch, config, rel, roots) else {
            return none;
        };
        let relative = rel_text(rel);
        let mut input = Input::new(path, text)
            .with_kind(kind)
            .with_bom(BomMode::Buffer)
            .with_relative_path(&relative);
        let declared = declared_genre(&read_block_under(text, path, kind, Some(config)));
        if let Some(genre) = &declared {
            input = input.with_declared_genre(genre);
        }
        let engine = probe.engine();
        let Ok(pre) = engine.preparse(&input) else {
            return none;
        };
        let genre = engine.detect_genre(&input, &pre).ok().flatten();
        // A failed conversion may be the probe's cached miss, so the lint reads again.
        Detected {
            genre,
            preparsed: (!pre.failed()).then_some(pre),
        }
    }

    /// The probe engine of `config`, built once for each config root, set of RST roots and
    /// load.
    fn probe(
        &self,
        epoch: u64,
        config: &LoadedConfig,
        rel: &Path,
        roots: &[PathBuf],
    ) -> Option<Arc<EngineLinter>> {
        let key = (config.root.clone(), roots.to_vec());
        // The probe shares the loaded catalogue: the settings and the rule-set handles are
        // taken under the lock, and the engine is built outside it.
        let (settings, sets, context) = {
            let loaded = self.loaded();
            match &loaded.state {
                State::Ready(ready) => {
                    if let Some(found) = ready.probes.get(&key) {
                        return Some(Arc::clone(found));
                    }
                    let settings =
                        probe_settings(&ready.catalog, config, rel, &Overrides::default()).ok()?;
                    (
                        settings,
                        ready.catalog.shared_sets(),
                        ready.catalog.context().cloned(),
                    )
                }
                State::Failed(_) => return None,
            }
        };
        let built = crate::rule_catalog::engine(context.as_ref(), sets, settings).ok()?;
        let built = self.rooted(built, roots.to_vec());
        let probe = Arc::new(EngineLinter::from_engine(built, HashMap::new()));
        let mut loaded = self.current(epoch)?;
        if let State::Ready(ready) = &mut loaded.state {
            ready.probes.insert(key, Arc::clone(&probe));
        }
        Some(probe)
    }

    fn resolve_settings(&self, path: &str, text: &str, epoch: u64) -> Result<Resolved, LintError> {
        let shown = |e: CliError| LintError(e.message);
        let file = Path::new(path);
        let (absolute, dir) = self.locate(file);
        let roots = self.rst_roots(file, &dir);
        let config = self.config_in(&dir, epoch).map_err(shown)?;
        let none = LoadedConfig::without_files(self.root.clone());
        let (config_ref, rel) = match &config {
            Some(config) => (
                config.as_ref(),
                absolute
                    .strip_prefix(&config.root)
                    .map_or_else(|_| absolute.clone(), Path::to_path_buf),
            ),
            None => (&none, PathBuf::from(path)),
        };
        // The catalog stays in the shared state, so take what the settings need under the
        // lock and build the engine outside it.
        // The buffer is read and its genre chosen before the lock: both take the lock
        // themselves, and neither should hold it while it parses.
        // The layers carry the path into their diagnostics and into the location of a
        // refused value, so they get it relative to the root (policies.md, section 1.7).
        let shown_path = slopvac_fs::display_under_root(file, &self.root);
        let kind = slopvac_lsp::buffer_kind(path);
        let blocks = DocumentBlocks::read(text, &shown_path, kind, config.as_deref());
        let detected = self.detected_genre(epoch, path, text, config_ref, &rel, &roots);
        let layers = DocumentLayers::from_blocks(&blocks).with_detected_genre(detected.genre);
        let (settings, terms, spelling, key, context) = {
            let loaded = self.loaded();
            let ready = match &loaded.state {
                State::Ready(ready) => ready,
                State::Failed(why) => return Err(LintError(why.clone())),
            };
            // A front matter name that lint refuses stops the document here too, as an unknown
            // genre does. The notice of an unknown rule id has no place in an editor.
            lint_settings::validate_front_matter(&blocks, &ready.catalog, &self.root)
                .map_err(shown)?;
            let (settings, terms, spelling, key) = settings_for(
                &ready.catalog,
                config_ref,
                &rel,
                &Overrides::default(),
                &layers,
            )
            .map_err(shown)?;
            (
                settings,
                terms,
                spelling,
                key,
                ready.catalog.context().cloned(),
            )
        };
        // The terms files are read outside the lock, and the declared single-word terms join
        // the spelling rule as in `slopvac lint`. The words they add are part of the key, so a
        // changed terms file never reuses an engine built for the old words.
        let (spelling, entries) =
            lint_terms::spelling_with_terms(&spelling, &terms, &self.root, &TermsFile::load)
                .map_err(shown)?;
        // The engine's RST adapter is told the roots, so they are part of its key.
        let key = format!("{key}{:?}{roots:?}", spelling.allow());
        let (cached, sets) = {
            let loaded = self.loaded();
            let ready = match &loaded.state {
                State::Ready(ready) => ready,
                State::Failed(why) => return Err(LintError(why.clone())),
            };
            let cached = ready.engines.get(&key).cloned();
            // The rule-set handles are cloned only when an engine is to be built.
            let sets = if cached.is_none() {
                ready.catalog.sets_for(&spelling).map_err(shown)?
            } else {
                Vec::new()
            };
            (cached, sets)
        };
        let engine = if let Some(engine) = cached {
            engine
        } else {
            let reasons = slopvac_lsp::exception_names(sets.iter().map(Arc::as_ref));
            let built = lint_terms::build_with_entries(
                context.as_ref(),
                sets,
                settings,
                &terms,
                entries,
                &self.root,
            )
            .map_err(shown)?;
            let built = self.rooted(built, roots);
            let engine = Arc::new(EngineLinter::from_engine(built, reasons));
            #[cfg(test)]
            self.paused_at(Stage::EngineBuilt);
            match self.current(epoch) {
                Some(mut loaded) => match &mut loaded.state {
                    State::Ready(ready) => {
                        if let Some(existing) = ready.engines.get(&key) {
                            Arc::clone(existing)
                        } else {
                            ready.engines.insert(key, Arc::clone(&engine));
                            engine
                        }
                    }
                    State::Failed(_) => engine,
                },
                None => engine,
            }
        };
        Ok(Resolved {
            engine,
            relative: config.as_ref().map(|_| rel_text(&rel)),
            genre: declared_genre(&read_block_under(text, path, kind, config.as_deref())),
            preparsed: detected.preparsed,
        })
    }
}

impl Linter for ProjectLinter {
    fn lint(&self, path: &str, text: &str) -> Result<Linted, LintError> {
        let resolved = self.project.resolve(path, text)?;
        resolved.engine.lint_resolved(
            path,
            text,
            resolved.relative.as_deref(),
            resolved.genre.as_deref(),
            resolved.preparsed.as_ref(),
        )
    }

    fn allow_reasons(&self, path: &str, text: &str, site: usize, rule: &RuleId) -> Vec<String> {
        self.project.resolve(path, text).map_or_else(
            |_| Vec::new(),
            |resolved| resolved.engine.allow_reasons(path, text, site, rule),
        )
    }

    fn reload(&self, open: &[String]) -> Reloaded {
        match self.project.load(open) {
            Ok(notices) => Reloaded::new(notices, None),
            Err(failure) => Reloaded::new(Vec::new(), Some((*failure).shown())),
        }
    }

    fn watched(&self) -> Vec<PathBuf> {
        self.project.loaded().dependencies.iter().cloned().collect()
    }

    fn watches(&self, path: &Path) -> bool {
        // `a/../b` and `b` are one file; the dependencies are stored in the second form.
        let path = slopvac_fs::lexical_normalize(path);
        self.project.loaded().dependencies.contains(&path)
    }

    fn take_notices(&self) -> Vec<Notice> {
        match &mut self.project.loaded().state {
            State::Ready(ready) => std::mem::take(&mut ready.pending),
            State::Failed(_) => Vec::new(),
        }
    }
}

impl Check for ProjectCheck {
    fn check(&self, path: &str, text: &str) -> Vec<Problem> {
        // A config that failed to load gives no policy to check against.
        let Ok(epoch) = self.project.epoch() else {
            return Vec::new();
        };
        let (_, dir) = self.project.locate(Path::new(path));
        let Ok(config) = self.project.config_in(&dir, epoch) else {
            return Vec::new();
        };
        let policy = config
            .as_deref()
            .map_or_else(Policy::core, Policy::from_config);
        slopvac_lsp::FrontMatterCheck::new(policy).check(path, text)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::time::Duration;

    use super::*;

    const WAIT: Duration = Duration::from_secs(20);

    /// A failure of the parser has no position, so the language server shows it on the file
    /// and not at byte 0, while malformed TOML keeps its position.
    #[test]
    fn a_parser_failure_has_no_position_in_the_language_server() {
        let dir = tempfile::tempdir().unwrap();
        let server = project_linter(dir.path());
        let project = &server.linter.project;
        let malformed =
            slopvac_config::check_text("slopvac.toml", "a = \n".to_owned()).unwrap_err();
        assert!(project.failure_of(&malformed).position.is_some());
        let mut failure = malformed;
        if let ConfigError::Rejected(rejected) = &mut failure {
            rejected.diagnostics[0].located = false;
        }
        assert!(project.failure_of(&failure).position.is_none());
    }
    const SLOPPY: &str = "We leverage a robust, seamless solution to delve into the data.\n";
    const LEXICON: &str = "core:prose-inflation.slop-lexicon";
    const LEXICON_OFF: &str =
        "schema_version = 3\n\n[rules]\n\"prose-inflation.slop-lexicon\" = \"off\"\n";

    #[test]
    fn a_full_cache_evicts_one_cold_entry_for_a_new_key() {
        let mut cache = Bounded::new(2);
        cache.insert("a", 1);
        cache.insert("b", 2);
        assert_eq!(cache.get("a"), Some(&1));
        cache.insert("c", 3);
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.get("a"), Some(&1));
        assert_eq!(cache.get("b"), None);
        assert_eq!(cache.get("c"), Some(&3));
    }

    #[test]
    fn an_occasional_cold_key_does_not_flush_the_hot_ones() {
        let mut cache = Bounded::new(4);
        let mut builds = 0;
        let mut lookup = |cache: &mut Bounded<u32, u32>, key: u32| {
            if cache.get(&key).is_none() {
                builds += 1;
                cache.insert(key, key);
            }
        };
        for hot in 0..3 {
            lookup(&mut cache, hot);
        }
        for cold in 100..120 {
            for hot in 0..3 {
                lookup(&mut cache, hot);
            }
            lookup(&mut cache, cold);
        }
        assert_eq!(
            builds,
            3 + 20,
            "each hot key builds once, each cold key once"
        );
    }

    #[test]
    fn replacing_a_key_of_a_full_cache_keeps_the_other_entries() {
        let mut cache = Bounded::new(2);
        cache.insert("a", 1);
        cache.insert("b", 2);
        cache.insert("b", 3);
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.get("a"), Some(&1));
        assert_eq!(cache.get("b"), Some(&3));
    }

    /// A project with a nested config in `sub/` that turns the lexicon rule off.
    fn nested_project() -> (tempfile::TempDir, PathBuf, ProjectServer) {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().canonicalize().expect("canonical");
        std::fs::create_dir(root.join("sub")).expect("mkdir");
        std::fs::write(root.join("slopvac.toml"), "schema_version = 3\n").expect("config");
        std::fs::write(root.join("sub/slopvac.toml"), LEXICON_OFF).expect("nested config");
        let server = project_linter(&root);
        assert!(server.failure.is_none(), "a project");
        (dir, root, server)
    }

    /// Make the next lookup that reaches `stage` report on the first channel and wait for the
    /// second. Other stages pass.
    fn pause_at(project: &Project, stage: Stage) -> (Receiver<()>, Sender<()>) {
        let (reached_tx, reached) = channel();
        let (proceed, proceed_rx) = channel::<()>();
        let proceed_rx = Mutex::new(proceed_rx);
        let reached_tx = Mutex::new(reached_tx);
        *project.pause.lock().unwrap() = Some(Arc::new(move |at| {
            if at == stage {
                reached_tx.lock().unwrap().send(()).unwrap();
                proceed_rx.lock().unwrap().recv_timeout(WAIT).unwrap();
            }
        }));
        (reached, proceed)
    }

    fn lexicon_found(linter: &ProjectLinter, path: &Path) -> bool {
        let linted = linter
            .lint(&path.display().to_string(), SLOPPY)
            .expect("linted");
        linted
            .findings
            .iter()
            .any(|f| f.rule_id().to_string() == LEXICON)
    }

    /// A buffer chooses the same genre whatever its kind: the probe engine reads a
    /// reStructuredText buffer with its own adapter, as the lint of the buffer does. The path
    /// `design/` is a weight 3 signal of `internal`, whose minimum score is 3.
    #[rstest::rstest]
    #[case::markdown("design/a.md")]
    #[case::mdx("design/a.mdx")]
    #[case::restructuredtext("design/a.rst")]
    fn a_buffer_of_any_kind_gets_the_detected_genre(#[case] path: &str) {
        let (_dir, root, server) = nested_project();
        let project = Arc::clone(&server.linter.project);
        let epoch = project.epoch().expect("a loaded project");
        let config = LoadedConfig::without_files(root.clone());
        let detected = project.detected_genre(
            epoch,
            path,
            "# Notes\n\nText.\n",
            &config,
            Path::new(path),
            std::slice::from_ref(&root),
        );
        assert_eq!(
            detected.genre.map(|g| g.id.as_str().to_owned()).as_deref(),
            Some("internal")
        );
    }

    /// The genre choice reads the buffer, and the lint reuses that read: a buffer is parsed
    /// once whatever its kind, with the project state free of any parse while it runs.
    #[rstest::rstest]
    #[case::markdown("a.md")]
    #[case::mdx("a.mdx")]
    fn a_buffer_is_read_once_for_its_genre_and_its_lint(#[case] name: &str) {
        let (_dir, root, server) = nested_project();
        let path = root.join(name).display().to_string();
        let before = slopvac_engine::preparse_reads();
        server.linter.lint(&path, SLOPPY).expect("linted");
        assert_eq!(slopvac_engine::preparse_reads() - before, 1);
    }

    /// An RST driver that answers with one paragraph of [`SLOPPY`], so a read that worked has
    /// a finding. The script lives outside the project, as an interpreter must.
    fn converter(dir: &Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let json = r#"{"docutils":"0.21.2","nodes":[{"tag":"paragraph","start":1,"end":1,"pieces":[{"k":"t","t":"We leverage a robust, seamless solution to delve into the data."}],"containers":[]}]}"#;
        let path = dir.join("converter");
        std::fs::write(
            &path,
            format!("#!/bin/sh\ncat >/dev/null\nprintf '%s' '{json}'\n"),
        )
        .expect("script");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("mode");
        path
    }

    fn use_converter(project: &Project, interpreter: PathBuf) {
        let mut options = slopvac_engine::rst::RstOptions::default();
        options.interpreter = Some(interpreter);
        *project.rst.lock().unwrap() = Some(options);
    }

    /// A reStructuredText buffer that converts is read once, for its genre and its lint.
    #[test]
    fn a_converted_rst_buffer_is_read_once_for_its_genre_and_its_lint() {
        let (_dir, root, server) = nested_project();
        let tools = tempfile::tempdir().expect("tempdir");
        use_converter(&server.linter.project, converter(tools.path()));
        let path = root.join("a.rst").display().to_string();
        let before = slopvac_engine::preparse_reads();
        let linted = server.linter.lint(&path, SLOPPY).expect("linted");
        assert_eq!(slopvac_engine::preparse_reads() - before, 1);
        assert!(
            linted
                .findings
                .iter()
                .any(|f| f.rule_id().to_string() == LEXICON),
            "a converted buffer has findings"
        );
    }

    /// A read whose converter failed is not reused: the probe engine keeps its failed search
    /// for the life of the probe, and an engine that is built later may find the converter.
    #[test]
    fn a_failed_rst_read_is_not_carried_into_the_lint() {
        let (_dir, root, server) = nested_project();
        let project = Arc::clone(&server.linter.project);
        let tools = tempfile::tempdir().expect("tempdir");
        use_converter(&project, tools.path().join("missing"));
        let path = root.join("a.rst").display().to_string();
        let epoch = project.epoch().expect("a loaded project");
        let config = LoadedConfig::without_files(root.clone());
        let detected = project.detected_genre(
            epoch,
            &path,
            SLOPPY,
            &config,
            Path::new("a.rst"),
            std::slice::from_ref(&root),
        );
        assert!(detected.preparsed.is_none(), "a failed read is dropped");
        // The converter appears. The probe still holds its failed search, and the lint engine
        // is new.
        use_converter(&project, converter(tools.path()));
        let linted = server.linter.lint(&path, SLOPPY).expect("linted");
        assert!(
            linted
                .findings
                .iter()
                .any(|f| f.rule_id().to_string() == LEXICON),
            "the lint reads the buffer again with the converter"
        );
    }

    /// An indented `# Changelog` is a heading only in MDX, where it scores the `change-comms`
    /// heading signal (3, the minimum), and that genre turns the history rule off. The
    /// extension decides the kind whatever its case, as discovery in `slopvac lint` reads it.
    const MDX_CHANGELOG: &str =
        "    # Changelog\n\nThe retry loop landed in commit 3f9a2c1 after the outage.\n";

    #[test]
    fn an_upper_case_mdx_buffer_gets_the_genre_of_mdx() {
        let (_dir, root, server) = nested_project();
        let project = Arc::clone(&server.linter.project);
        let epoch = project.epoch().expect("a loaded project");
        let config = LoadedConfig::without_files(root.clone());
        let detected = project.detected_genre(
            epoch,
            "doc.MDX",
            MDX_CHANGELOG,
            &config,
            Path::new("doc.MDX"),
            std::slice::from_ref(&root),
        );
        assert_eq!(
            detected.genre.map(|g| g.id.as_str().to_owned()).as_deref(),
            Some("change-comms")
        );
    }

    /// A `# Changelog` line is a heading only when the buffer is read as Markdown, where it
    /// scores the `change-comms` heading signal (3, the minimum). An HTML read makes every
    /// line a paragraph and scores no heading, so the buffer gets the default genre.
    const HTML_CHANGELOG: &str = "# Changelog\n\n<p>The retry loop landed.</p>\n";

    #[test]
    fn an_html_buffer_gets_the_genre_of_html() {
        let (_dir, root, server) = nested_project();
        let project = Arc::clone(&server.linter.project);
        let epoch = project.epoch().expect("a loaded project");
        let config = LoadedConfig::without_files(root.clone());
        let detected = project.detected_genre(
            epoch,
            "doc.html",
            HTML_CHANGELOG,
            &config,
            Path::new("doc.html"),
            std::slice::from_ref(&root),
        );
        assert_eq!(
            detected.genre.map(|g| g.id.as_str().to_owned()).as_deref(),
            Some("consumer")
        );
    }

    /// Read as front matter, the block would give the buffer the genre `change-comms`, which
    /// turns the history rule off. An HTML buffer has no front matter, so the rule reports.
    const HTML_FRONT_MATTER: &str = "---\nslopvac:\n  v: 3\n  genre: change-comms\n---\n\
        <p>The retry loop landed in commit 3f9a2c1 after the outage.</p>\n";

    #[test]
    fn an_html_buffer_ignores_a_front_matter_genre() {
        let (_dir, root, server) = nested_project();
        let linted = server
            .linter
            .lint(
                &root.join("doc.html").display().to_string(),
                HTML_FRONT_MATTER,
            )
            .expect("linted");
        let rules: Vec<String> = linted
            .findings
            .iter()
            .map(|f| f.rule_id().to_string())
            .collect();
        assert!(
            rules
                .iter()
                .any(|r| r == "core:docs-discipline.history-internal-reference"),
            "{rules:?}"
        );
    }

    #[test]
    fn an_upper_case_mdx_buffer_lints_as_mdx() {
        let (_dir, root, server) = nested_project();
        let linted = server
            .linter
            .lint(&root.join("doc.MDX").display().to_string(), MDX_CHANGELOG)
            .expect("linted");
        let rules: Vec<String> = linted
            .findings
            .iter()
            .map(|f| f.rule_id().to_string())
            .collect();
        assert!(
            !rules
                .iter()
                .any(|r| r == "core:docs-discipline.history-internal-reference"),
            "{rules:?}"
        );
    }

    #[test]
    fn a_config_read_that_a_reload_overtook_does_not_refill_the_cache() {
        let (_dir, root, server) = nested_project();
        let linter = server.linter;
        let project = Arc::clone(&linter.project);
        let (reached, proceed) = pause_at(&project, Stage::ConfigRead);
        let document = root.join("sub/a.md");
        std::thread::scope(|scope| {
            let early = scope.spawn(|| lexicon_found(&linter, &document));
            // The lookup has read the nested config and is about to cache it.
            reached.recv_timeout(WAIT).unwrap();
            std::fs::write(root.join("sub/slopvac.toml"), "schema_version = 3\n").unwrap();
            linter.reload(&[document.display().to_string()]);
            proceed.send(()).unwrap();
            // It read the config before the edit, so what it saw is out of date.
            assert!(!early.join().unwrap());
        });
        *project.pause.lock().unwrap() = None;
        assert!(lexicon_found(&linter, &document));
    }

    #[test]
    fn an_engine_built_before_a_reload_is_not_cached_after_it() {
        let (_dir, root, server) = nested_project();
        let linter = server.linter;
        let project = Arc::clone(&linter.project);
        let (reached, proceed) = pause_at(&project, Stage::EngineBuilt);
        let document = root.join("a.md");
        std::thread::scope(|scope| {
            let early = scope.spawn(|| lexicon_found(&linter, &document));
            reached.recv_timeout(WAIT).unwrap();
            linter.reload(&[]);
            proceed.send(()).unwrap();
            early.join().unwrap();
        });
        let State::Ready(ready) = &project.loaded().state else {
            panic!("the reload succeeded");
        };
        assert_eq!(ready.engines.len(), 0);
    }

    /// The files of the fixture that the `lint_locale` integration test reads too: a terms file
    /// that declares `colour` and the `case_sensitive` `behaviour`, and a document with both.
    const FIXTURE_CONFIG: &str = include_str!("../tests/fixtures/spelling_terms/slopvac.toml");
    const FIXTURE_TERMS: &str = include_str!("../tests/fixtures/spelling_terms/terms.toml");
    const SPELLED: &str = include_str!("../tests/fixtures/spelling_terms/doc.md");
    const SPELLING: &str = "core:spelling.locale-variant";

    /// A project whose terms file declares `terms`, and its server.
    fn terms_project(terms: &str) -> (tempfile::TempDir, PathBuf, ProjectServer) {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().canonicalize().expect("canonical");
        std::fs::write(root.join("slopvac.toml"), FIXTURE_CONFIG).expect("config");
        std::fs::write(root.join("terms.toml"), terms).expect("terms");
        let server = project_linter(&root);
        assert!(server.failure.is_none(), "a project");
        (dir, root, server)
    }

    /// The spelling findings of [`SPELLED`] as the editor reports them, as `(line, column, text)`.
    fn flagged(linter: &ProjectLinter, root: &Path) -> Vec<(usize, usize, String)> {
        let path = root.join("doc.md").display().to_string();
        let linted = linter.lint(&path, SPELLED).expect("linted");
        linted
            .findings
            .iter()
            .filter(|f| f.rule_id().to_string() == SPELLING)
            .map(|f| {
                (
                    f.start().line(),
                    f.start().column(),
                    f.matched_text().to_owned(),
                )
            })
            .collect()
    }

    fn word(line: usize, text: &str) -> (usize, usize, String) {
        (line, 5, text.to_owned())
    }

    const BOTH_TERMS: &str = "schema_version = 3\n\n[[terms]]\nterm = \"colour\"\nkind = \"product\"\n\n[[terms]]\nterm = \"behaviour\"\nkind = \"product\"\n";
    const CASE_SENSITIVE: &str = "schema_version = 3\n\n[[terms]]\nterm = \"colour\"\nkind = \"product\"\ncase_sensitive = true\n";

    /// The fixture's terms file: `colour` is declared and `behaviour` is `case_sensitive`, so
    /// the one finding left is that `behaviour`, as in `slopvac lint`.
    #[test]
    fn a_declared_single_word_term_is_not_flagged_as_a_spelling() {
        let (_dir, root, server) = terms_project(FIXTURE_TERMS);
        assert_eq!(flagged(&server.linter, &root), [word(3, "behaviour")]);
    }

    #[test]
    fn a_case_sensitive_term_is_still_flagged_as_a_spelling() {
        let (_dir, root, server) = terms_project(CASE_SENSITIVE);
        assert_eq!(
            flagged(&server.linter, &root),
            [word(3, "behaviour"), word(7, "colour")]
        );
    }

    /// The engine cache key holds the words the terms add, so an engine built for the old
    /// terms file is not reused after the file changes under the same path.
    #[test]
    fn an_edited_terms_file_gets_its_own_engine() {
        let (_dir, root, server) = terms_project(FIXTURE_TERMS);
        assert_eq!(flagged(&server.linter, &root), [word(3, "behaviour")]);
        std::fs::write(root.join("terms.toml"), BOTH_TERMS).expect("terms");
        assert_eq!(flagged(&server.linter, &root), []);
        std::fs::write(root.join("terms.toml"), CASE_SENSITIVE).expect("terms");
        assert_eq!(flagged(&server.linter, &root).len(), 2);
    }

    /// Every distinct allowlist builds its own spelling set, and the catalogue keeps at most
    /// `MAX_BUILT_SPELLINGS` of them however many a long session meets.
    #[test]
    fn many_distinct_terms_files_leave_a_bounded_number_of_spelling_sets() {
        let (_dir, root, server) = terms_project(FIXTURE_TERMS);
        for n in 0..40 {
            let terms = format!(
                "schema_version = 3\n\n[[terms]]\nterm = \"zorb{}\"\nkind = \"product\"\n",
                "x".repeat(n + 1)
            );
            std::fs::write(root.join("terms.toml"), terms).expect("terms");
            // Still flags both words: the allowlist differs, the document does not.
            assert_eq!(flagged(&server.linter, &root).len(), 2);
        }
        let project = &server.linter.project;
        let State::Ready(ready) = &project.loaded().state else {
            panic!("the project is ready");
        };
        let built = ready.catalog.built_spellings();
        // The cap is 16, the one of the engine cache: 40 allowlists leave at most that many.
        assert!((1..=16).contains(&built), "{built} spelling sets held");
    }

    /// Under cache pressure, a hot engine that is touched between cold misses is built once.
    #[test]
    fn a_hot_engine_is_not_rebuilt_after_cold_misses() {
        let (_dir, root, server) = terms_project(FIXTURE_TERMS);
        let path = root.join("doc.md").display().to_string();
        let project = &server.linter.project;
        let hot = project.resolve(&path, SPELLED).expect("hot").engine;
        for n in 0..(MAX_ENGINES * 3) {
            let terms = format!(
                "schema_version = 3\n\n[[terms]]\nterm = \"zorb{}\"\nkind = \"product\"\n",
                "x".repeat(n + 1)
            );
            std::fs::write(root.join("terms.toml"), terms).expect("terms");
            project.resolve(&path, SPELLED).expect("cold");
            std::fs::write(root.join("terms.toml"), FIXTURE_TERMS).expect("terms");
            let again = project.resolve(&path, SPELLED).expect("hot").engine;
            assert!(
                Arc::ptr_eq(&hot, &again),
                "the hot engine was rebuilt after miss {n}"
            );
        }
    }
}
