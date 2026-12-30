//! The language server's view of the project: the settings and the rules of each open
//! document, and what a change to a config file, a plugin lock or the per-user plugin state
//! drops.
//!
//! A document gets the settings `slopvac lint` would give it: the nearest `slopvac.toml`
//! of its directory, with the `[[overrides]]` and `[[genres]]` blocks that match its path
//! (see [`crate::engine::settings_for`]). A buffer with no config on its path gets the core
//! defaults, as a file does in a lint run. One engine serves every document whose config and
//! settings are equal.
//!
//! The rules of a document are the ones its nearest config gives it in a lint run (config.md,
//! section 1.3.5): the core rules, the term-casing rules and the rules of the synced plugins
//! that config lists, loaded through the lock that `lint` reads for it ([`LoadedConfig::plugins_root`]). The folder the server
//! runs in chooses none of them for a document, though the server loads the catalogue of its
//! config at startup, so a config there that fails shows at once. Each config has one catalogue, built when a document first
//! needs it and shared by every document under that config. Every catalogue shares the
//! built-in rules of one core catalogue.
//!
//! A config or a plugin that cannot be loaded leaves only its own documents looking unchecked:
//! each of them is reported as not linted, with the error as the reason, until a change lets
//! the config load. Documents under other configs keep their findings. A result is never
//! computed from earlier settings, because it would pass for a result of the config on disk.
//!
//! A change to a watched file drops what was built from it: the catalogue of each config that
//! read it (a config file, a file it extends, or the plugin lock it loaded through), with every
//! engine and probe built from that catalogue. A change to the per-user files that every plugin
//! load reads (the trust record, the revocation cache and the provenance floors) drops every
//! catalogue that loaded a plugin, so a plugin revoked while the server runs is refused at the
//! next lint. Each reload also drops every catalogue that failed, so the
//! next lint tries it again, and it looks up the nearest config of each folder again. The
//! other catalogues stay.
//!
//! Each file to watch keeps a stamp of what it held when it joined the list, and a catalogue
//! keeps one of each file it read, taken as its build began ([`crate::lsp_stamp`]). A change
//! made before the client took the watch of a file sends no event, so each time the client
//! acknowledges a watch registration, the first one or a replacement, the server reloads for
//! each file whose stamp differs from the disk, also one that a build still running reads.
//! A catalogue decides which plugins load, so it is never used while a file it read differs
//! from its stamp: a new one is compared with the disk before it joins the cache, and a
//! cached one each time a lint uses it while the acknowledged watch does not cover every file
//! it read. A lint whose catalogue differs reads its config again and builds the catalogue
//! again, once; when that build differs too, the lint fails and nothing is cached.
//!
//! Every reload counts an epoch. Work that began under an earlier epoch (a config read, a
//! catalogue or an engine build) may finish after a reload, and its result must not enter the
//! caches of the new one, so each insert names the epoch it began under and is dropped when
//! that is no longer current. An engine or a probe also names the catalogue it was built
//! from, and is dropped when the cache no longer holds that very catalogue: one that was
//! evicted while the engine was built must not leave the engine to its successor.
//!
//! The caches hold at most [`MAX_CATALOGS`] catalogues, [`MAX_CONFIGS`] directories and
//! [`MAX_ENGINES`] engines. A full cache drops its least recently used entry before a new key
//! goes in, and a dropped catalogue takes its engines and probes with it. Every entry can be
//! built again from disk, and a lint that holds an engine keeps it alive through its `Arc`.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use slopvac_config::frontmatter::Policy;
use slopvac_config::{ConfigError, Discovery, LoadedConfig, Presets};
use slopvac_engine::{Input, Preparsed};
use slopvac_lsp::{
    Check, ConfigFailure, Drained, EngineLinter, FailurePosition, LintError, Linted, Linter,
    Problem, Reloaded, Server,
};
use slopvac_model::{BomMode, ConfigSource, GenreResult, Notice, RuleId};

use crate::bounded::Bounded;
use crate::engine::plugin_sets::{ConfigKey, SetKey, config_file};
use crate::engine::{
    config_error, declared_genre, probe_settings, read_block_under, rel_text, rst_roots,
    settings_for,
};
use crate::errors::CliError;
use crate::lint_settings::{self, DocumentBlocks, DocumentLayers, Located, Overrides};
use crate::lint_terms;
use crate::lsp_stamp::{self, Stamp};
use crate::rule_catalog::{Catalog, Purpose, RunPlugins};
use slopvac_terms::TermsFile;

/// How many directories the config cache holds.
const MAX_CONFIGS: usize = 256;
/// How many engines the engine cache holds. An engine owns its compiled rule sets, so this
/// is the smaller bound.
const MAX_ENGINES: usize = 16;
/// How many catalogues the server holds, one for each config whose documents it lints. A
/// catalogue holds the compiled rules of its config's plugins, so this is the smallest bound.
/// The core defaults of a buffer under no config take the core catalogue, which is not
/// counted.
const MAX_CATALOGS: usize = 8;

/// What the language server needs from the project: the linter, the config warnings and the
/// extra checks it runs next to the engine. Term casing comes from the engine.
pub(crate) struct ProjectServer {
    /// Lints each document with its own settings, and reloads on request.
    pub linter: ProjectLinter,
    /// Warnings about the config.
    pub notices: Vec<Notice>,
    /// The configs that could not be loaded at startup, and why.
    pub failures: Vec<ConfigFailure>,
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
        self.failures
            .into_iter()
            .fold(server, Server::with_startup_failure)
    }
}

/// Why a config could not be loaded, with where to show it.
#[derive(Debug, Clone)]
struct LoadFailure {
    error: CliError,
    /// Absolute path of the file that failed.
    path: PathBuf,
    /// Where the error is in that file. It holds no text of the file, so a failure kept for
    /// each failing config stays small.
    position: Option<FailurePosition>,
}

impl LoadFailure {
    /// The failure as the language server shows it on the file that failed.
    fn shown(&self) -> ConfigFailure {
        ConfigFailure::new(
            self.error.code,
            self.error.message.clone(),
            self.path.clone(),
        )
        .at(self.position)
    }
}

/// What an engine is built for: the config, the plugin set of its catalogue, and its settings
/// with the terms entries and the RST roots.
type EngineKey = (ConfigKey, Option<SetKey>, String);

/// What a probe engine is built for: the config, the plugin set of its catalogue, and the RST
/// roots of the buffer.
type ProbeKey = (ConfigKey, Option<SetKey>, Vec<PathBuf>);

/// A notice and the key that shows it once.
type Keyed = ((String, String), Notice);

/// A cached catalogue, and whether the acknowledged watch covers every file it read.
type Cached = (Arc<Built>, bool);

/// What each of some files held, by name ([`lsp_stamp::stamp`]).
type Stamps = BTreeMap<PathBuf, Option<Stamp>>;

/// As many reads of one directory's config as a lookup makes before it gives up on a config
/// whose list of files keeps changing ([`read_stamped`]).
const MAX_READS: usize = 3;

/// A config as one read of its directory found it, with what each file the read went through
/// held before that read began, under each name it has (see [`watch_all`]): a change made
/// while the read ran differs from its stamp. The catalogue of the config carries these
/// stamps ([`Built::inputs`]).
#[derive(Clone)]
struct ConfigRead {
    config: Arc<LoadedConfig>,
    stamps: Arc<Stamps>,
}

/// A config read that failed, with the stamps of the files it read taken before it began, as
/// a [`ConfigRead`] keeps them: a file repaired after the read failed then differs from its
/// stamp once the client's watch covers it.
struct FailedRead {
    error: ConfigError,
    stamps: Stamps,
}

/// A warning that a catalogue gave and the server has not taken yet, with what drops it: the
/// files whose change drops that catalogue, and whether a change of the plugin state does. It
/// outlives the catalogue when the cache evicts it, as the build that gave it finished.
struct Pending {
    key: ConfigKey,
    watched: BTreeSet<PathBuf>,
    plugins: bool,
    keyed: Keyed,
}

/// The catalogue of one config, and what drops it.
struct Built {
    /// The rules, or why they did not load. A failure is kept until the next reload, so a
    /// config that fails is not loaded again for every keystroke.
    catalog: Result<Arc<Catalog>, Arc<LoadFailure>>,
    /// The canonical config root and the digest of the lock its plugins loaded from; `None`
    /// when the config lists no plugin.
    set: Option<SetKey>,
    /// The files whose change drops it: the config's own files, the files it extends, and the
    /// plugin lock its plugins load through, each under every name it has (see [`watch_all`]).
    watched: BTreeSet<PathBuf>,
    /// Whether the config lists a plugin, so a change of the plugin state drops it.
    plugins: bool,
    /// What each file the build read held when it began: the files in `watched` and, for a
    /// config that lists a plugin, each name of the plugin state. The config files keep the
    /// stamps of the read that parsed them ([`ConfigRead`]). A file that differs once the
    /// client's watch covers it changed unreported, and drops the catalogue
    /// ([`Linter::reconcile`]).
    inputs: Stamps,
}

impl Built {
    /// The catalogue of the core defaults, which reads no file.
    fn core(core: &Arc<Catalog>) -> Self {
        Self {
            catalog: Ok(Arc::clone(core)),
            set: None,
            watched: BTreeSet::new(),
            plugins: false,
            inputs: BTreeMap::new(),
        }
    }
}

/// What a successful load of the project holds.
struct Ready {
    /// The built-in rules, which every catalogue shares.
    core: Arc<Catalog>,
    /// The catalogue of each config.
    catalogs: Bounded<ConfigKey, Arc<Built>>,
    /// The nearest config of each directory, as `slopvac lint` finds it.
    configs: Bounded<PathBuf, Option<ConfigRead>>,
    /// One engine for each config, distinct settings set and set of RST roots.
    engines: Bounded<EngineKey, Arc<EngineLinter>>,
    /// One engine for each config and set of RST roots, built from the settings before any
    /// genre layer. It reads a buffer and chooses its genre, which the settings of the buffer
    /// then follow.
    probes: Box<Bounded<ProbeKey, Arc<EngineLinter>>>,
    /// The warnings shown so far, so a config that several directories share warns once.
    notified: HashSet<(String, String)>,
    /// Warnings from configs that linting found, not yet handed to the server, each with the
    /// config whose catalogue gave it and the key it is marked under in `notified`.
    pending: Vec<Pending>,
    /// Failures of catalogues that linting built, not yet handed to the server, one for each
    /// file that failed.
    failures: Vec<ConfigFailure>,
    /// The file that the failed config read of each directory shows its failure on, since the
    /// last reload began.
    read_failed: BTreeMap<PathBuf, PathBuf>,
    /// The file that the failed catalogue of each config shows its failure on, since the last
    /// reload began. It outlives the catalogue when the cache evicts it.
    catalog_failed: BTreeMap<ConfigKey, PathBuf>,
    /// The files whose failure a later read of the same directory's config, or a later build of
    /// the same config's catalogue, no longer finds, and no other failed read or catalogue
    /// still shows, not yet handed to the server.
    cleared: Vec<PathBuf>,
}

impl Ready {
    /// Nothing built yet, over the built-in rules of `core`.
    fn new(core: Arc<Catalog>) -> Self {
        Self {
            core,
            catalogs: Bounded::new(MAX_CATALOGS),
            configs: Bounded::new(MAX_CONFIGS),
            engines: Bounded::new(MAX_ENGINES),
            probes: Box::new(Bounded::new(MAX_CONFIGS)),
            notified: HashSet::new(),
            pending: Vec::new(),
            failures: Vec::new(),
            read_failed: BTreeMap::new(),
            catalog_failed: BTreeMap::new(),
            cleared: Vec::new(),
        }
    }

    /// Note what the new catalogue of `key` loaded to, `catalog`: a failure is queued for the
    /// server, once for each file, and shows on its file until a catalogue of `key` loads or
    /// fails on another file, which clears it ([`Self::release`]).
    fn track_failure(&mut self, key: &ConfigKey, catalog: &Result<Arc<Catalog>, Arc<LoadFailure>>) {
        let displaced = match catalog {
            Err(failure) => {
                if !self.failures.iter().any(|f| f.path == failure.path) {
                    // One failure for each file: configs that extend one broken file queue its
                    // text once, checked before the text is copied.
                    self.failures.push(failure.shown());
                }
                self.catalog_failed
                    .insert(key.clone(), failure.path.clone())
                    .filter(|earlier| *earlier != failure.path)
            }
            Ok(_) => self.catalog_failed.remove(key),
        };
        if let Some(file) = displaced {
            self.release(file);
        }
    }

    /// Queue `file`, whose failure a later read or build no longer finds, to be cleared, unless
    /// a failed read or catalogue still shows on it (config.md, section 2.2).
    fn release(&mut self, file: PathBuf) {
        if self.read_failed.values().any(|other| *other == file)
            || self.catalog_failed.values().any(|other| *other == file)
        {
            return;
        }
        self.failures.retain(|failure| failure.path != file);
        self.cleared.push(file);
    }

    /// Whether `scope` names the catalogue the cache holds now for its config, the very
    /// instance: an engine or a probe built from a catalogue that was dropped while it was
    /// built must not outlive it, or the next catalogue of that config would take it.
    fn holds(&self, scope: &Scope) -> bool {
        Arc::ptr_eq(&scope.catalog, &self.core)
            || self
                .catalogs
                .get(&scope.key)
                .and_then(|built| built.catalog.as_ref().ok())
                .is_some_and(|catalog| Arc::ptr_eq(catalog, &scope.catalog))
    }

    /// Drop the catalogue of each config in `keys`, with every engine and probe built from
    /// it. The warnings it queued stay queued, with their marks: the build that gave them
    /// finished, and an eviction says nothing about the files it read. A reload drops the
    /// ones whose files changed ([`Self::reset`]).
    fn forget(&mut self, keys: &BTreeSet<ConfigKey>) {
        self.catalogs.retain(|key, _| !keys.contains(key));
        self.engines.retain(|(key, ..), _| !keys.contains(key));
        self.probes.retain(|(key, ..), _| !keys.contains(key));
    }

    /// Start a reload after the files `changed` changed: drop what they invalidate, every
    /// catalogue that failed, and every directory's config. `plugin_state` holds the names of the
    /// per-user plugin state files. With no file named, nothing built is kept but the core
    /// catalogue.
    ///
    /// A warning not handed to the server yet stays queued while no change touches the files
    /// of the catalogue that gave it, also after the cache evicted that catalogue. One whose
    /// files changed is dropped with its mark, so the catalogue built again warns again when
    /// the warning still holds, and never twice.
    fn reset(&mut self, changed: &[PathBuf], plugin_state: &BTreeSet<PathBuf>) {
        let mut names = BTreeSet::new();
        watch_all(&mut names, changed);
        let names: BTreeSet<PathBuf> = names
            .into_iter()
            .map(|name| slopvac_fs::lexical_normalize(&name))
            .collect();
        let state_changed = plugin_state.iter().any(|n| names.contains(n));
        // Whether a change of `names` drops what was built from `watched`; with no file named,
        // everything goes.
        let touched = |watched: &BTreeSet<PathBuf>, plugins: bool| {
            changed.is_empty()
                || (plugins && state_changed)
                || watched.iter().any(|file| names.contains(file))
        };
        let stale: BTreeSet<ConfigKey> = self
            .catalogs
            .iter()
            .filter(|(_, built)| {
                built.catalog.is_err()
                    || touched(&built.watched, built.plugins)
                    || built.inputs.keys().any(|file| names.contains(file))
            })
            .map(|(key, _)| key.clone())
            .collect();
        let (dropped, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.pending)
            .into_iter()
            .partition(|p| stale.contains(&p.key) || touched(&p.watched, p.plugins));
        let dropped: HashSet<&(String, String)> = dropped.iter().map(|p| &p.keyed.0).collect();
        let queued: HashSet<&(String, String)> = kept.iter().map(|p| &p.keyed.0).collect();
        // The hooks notice shows once for each config in the whole session, so the mark of
        // one handed to the server outlives the reload; every other warning shows again.
        let hooks = hooks_notice_code();
        let notified: HashSet<(String, String)> = std::mem::take(&mut self.notified)
            .into_iter()
            .filter(|shown| {
                queued.contains(shown)
                    || (Some(&shown.0) == hooks.as_ref() && !dropped.contains(shown))
            })
            .collect();
        if changed.is_empty() {
            *self = Self::new(Arc::clone(&self.core));
        } else {
            self.forget(&stale);
            self.configs = Bounded::new(MAX_CONFIGS);
            self.failures.clear();
            // The reload reads the config of each folder again and shows what fails.
            self.read_failed.clear();
            self.catalog_failed.clear();
            self.cleared.clear();
        }
        self.notified = notified;
        self.pending = kept;
    }

    /// The warnings not handed to the server yet, which are handed to it now.
    fn take_pending(&mut self) -> Vec<Notice> {
        std::mem::take(&mut self.pending)
            .into_iter()
            .map(|p| p.keyed.1)
            .collect()
    }
}

/// The result of the last load. A reload keeps what no change touched.
enum State {
    /// The built-in rules could not be loaded. The text says why.
    Failed(String),
    /// Boxed, because a loaded project is far larger than the failure text.
    Ready(Box<Ready>),
}

struct Loaded {
    /// Counts loads. Work that began under another value is stale.
    epoch: u64,
    /// Every config file the configs in use read or tried to read, the plugin lock under each
    /// of their roots, and the per-user plugin state, absolute and normalised: the files to
    /// watch.
    dependencies: BTreeSet<PathBuf>,
    /// What each file to watch held when it joined them, or, for a file a build reads, when
    /// that build began, also while it runs. A file that differs from its stamp once the
    /// client's watch covers it changed unreported ([`Linter::reconcile`]).
    stamps: Stamps,
    /// The names of the per-user plugin state files that the files to watch hold, from the
    /// last load.
    state_names: BTreeSet<PathBuf>,
    /// The files that the watch registration the client acknowledged last watches, less each
    /// one that differed from its stamp at the check after that answer: a change of one of
    /// them sends an event. Empty from the moment the server replaces that registration
    /// ([`Linter::uncover`]) until the client acknowledges the replacement. A cached catalogue
    /// that read any other file is compared with the disk each time a lint uses it
    /// ([`Project::catalog`]).
    covered: BTreeSet<PathBuf>,
    state: State,
}

impl Loaded {
    /// Add the files of `stamps` to the files to watch, each with its stamp unless it has one.
    fn watch(&mut self, stamps: Stamps) {
        for (file, stamp) in stamps {
            self.dependencies.insert(file.clone());
            self.stamps.entry(file).or_insert(stamp);
        }
    }
}

/// A point in a lookup that a test can pause at, to interleave a reload there.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// A config was read from disk and is not in the cache yet.
    ConfigRead,
    /// A catalogue was built and is not in the cache yet.
    CatalogBuilt,
    /// An engine was built and is not in the cache yet.
    EngineBuilt,
    /// A probe engine was built and is not in the cache yet.
    ProbeBuilt,
}

#[cfg(test)]
type Pause = Arc<dyn Fn(Stage) + Send + Sync>;

struct Project {
    root: PathBuf,
    /// The per-user files that every plugin load reads: the trust record, the revocation cache
    /// and the provenance floors. A change of one drops every catalogue that loaded a plugin.
    /// Empty when the per-user state directory cannot be resolved. Each path is the one the
    /// load opens, not normalised: through a link, `..` leaves the link's target, so only
    /// [`names_of`] tells which files it names.
    plugin_state: Vec<PathBuf>,
    loaded: Mutex<Loaded>,
    #[cfg(test)]
    pause: Mutex<Option<Pause>>,
    /// The RST options that tests give every engine of the project.
    #[cfg(test)]
    rst: Mutex<Option<slopvac_engine::rst::RstOptions>>,
    /// The presets that tests give every config read of the project, in place of the core ones.
    #[cfg(test)]
    presets: std::sync::OnceLock<Arc<dyn Presets + Send + Sync>>,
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

/// The catalogue a document is linted under, with the keys of what is built from it.
struct Scope {
    key: ConfigKey,
    set: Option<SetKey>,
    catalog: Arc<Catalog>,
}

/// [`Linter`] over the whole project: it picks the engine of each document.
pub(crate) struct ProjectLinter {
    project: Arc<Project>,
}

/// Front-matter validation under the config of each document.
struct ProjectCheck {
    project: Arc<Project>,
}

/// The language server's linter for the documents under `root`, the directory the server runs
/// in: each document takes the shipped rules, the term-casing plugin, the synced plugins its
/// nearest config lists, the settings, the project's terms files and the blocklists, built the
/// same way `slopvac lint` builds an engine for it. The notices are the warnings about the
/// config of `root`, which the language server shows to the client, and the failures are the
/// configs of `root` that fail to load. A document under a config that fails reads as not
/// linted until a reload lets that config load.
pub(crate) fn project_linter(root: &Path) -> ProjectServer {
    let plugin_state = crate::run::plugin_dirs(&crate::env::SystemEnv, root.to_path_buf())
        .map_or_default(|dirs| {
            let state = &dirs.state_dir;
            [
                slopvac_plugins::trust::TrustStore::open(state).path(),
                state.join(slopvac_plugins::revoke::CACHE_FILE),
                state.join(slopvac_plugins::provenance::FILE_NAME),
            ]
            .into()
        });
    let project = Arc::new(Project {
        root: root.to_path_buf(),
        plugin_state,
        loaded: Mutex::new(Loaded {
            epoch: 0,
            dependencies: BTreeSet::new(),
            stamps: BTreeMap::new(),
            state_names: BTreeSet::new(),
            covered: BTreeSet::new(),
            // Replaced by the load below.
            state: State::Failed(String::new()),
        }),
        #[cfg(test)]
        pause: Mutex::new(None),
        #[cfg(test)]
        rst: Mutex::new(None),
        #[cfg(test)]
        presets: std::sync::OnceLock::new(),
    });
    let (_, notices, failures) = project.load(&[], &[]);
    ProjectServer {
        linter: ProjectLinter {
            project: Arc::clone(&project),
        },
        notices,
        failures,
        checks: vec![Arc::new(ProjectCheck { project })],
    }
}

/// The nearest config of `dir`, found again from disk with `presets`.
fn nearest(presets: &dyn Presets, dir: &Path) -> Result<Option<Arc<LoadedConfig>>, ConfigError> {
    Discovery::new(presets).nearest(dir)
}

/// The nearest config of `dir`, kept from a read that began after each file it went through
/// was stamped: `found` names the files, they are stamped, and the config is read again. A
/// read that goes through a file with no stamp yet, as when an `extends` entry changed
/// meanwhile, has its new files stamped and is read again, up to [`MAX_READS`] reads in all;
/// then the answer is `None`. A read that fails is kept the same way, with the stamps of the
/// files it went through. No config is the answer as it is: it builds nothing.
fn read_stamped(
    presets: &dyn Presets,
    dir: &Path,
    mut found: Result<Option<Arc<LoadedConfig>>, ConfigError>,
) -> Option<Result<Option<ConfigRead>, FailedRead>> {
    let mut stamps = Stamps::new();
    for reads in 1..=MAX_READS {
        let names = match &found {
            Ok(Some(config)) => config_names(config),
            Ok(None) => return Some(Ok(None)),
            Err(error) => error_names(error),
        };
        if names.iter().all(|name| stamps.contains_key(name)) {
            stamps.retain(|name, _| names.contains(name));
            return Some(match found {
                Ok(config) => Ok(config.map(|config| ConfigRead {
                    config,
                    stamps: Arc::new(stamps),
                })),
                Err(error) => Err(FailedRead { error, stamps }),
            });
        }
        if reads == MAX_READS {
            break;
        }
        for name in names {
            stamps
                .entry(name)
                .or_insert_with_key(|name| lsp_stamp::stamp(name));
        }
        found = nearest(presets, dir);
    }
    None
}

/// The files that the failed read `error` read or tried to read, each under every name it has
/// (see [`watch_all`]).
fn error_names(error: &ConfigError) -> BTreeSet<PathBuf> {
    let mut names = BTreeSet::new();
    watch_all(&mut names, error.dependencies());
    names
}

/// The files that `config` read, each under every name it has (see [`watch_all`]), absolute
/// and normalised.
fn config_names(config: &LoadedConfig) -> BTreeSet<PathBuf> {
    let mut names = BTreeSet::new();
    watch_all(&mut names, config.dependencies());
    names
        .iter()
        .map(|name| slopvac_fs::lexical_normalize(name))
        .collect()
}

/// Where `source` is in the config file at `path`, read again for it. `None` when the source
/// has no line, or the file cannot be read again. The text is dropped once the position is
/// known.
fn source_position(path: &Path, source: &ConfigSource) -> Option<FailurePosition> {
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
    FailurePosition::of(&text, offset)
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

/// The names of `file`: the one given, each link on the way to it, each file a link there
/// points to, also once that file is gone, so recreating it is still a change of the record,
/// each link that the target of such a link goes through, and the file of each of those names
/// in the directory the parent's links lead to, so a record under a linked state directory is
/// known by its real path too, also before it exists. A relative link points from the
/// directory it is in on disk.
fn names_of(file: &Path) -> BTreeSet<PathBuf> {
    // As many links as a path lookup follows, so a loop of links ends.
    const MAX_LINKS: usize = 40;
    let mut names = BTreeSet::new();
    let mut next = Some(file.to_path_buf());
    for _ in 0..MAX_LINKS {
        let Some(name) = next.take() else { break };
        if !names.insert(name.clone()) {
            break;
        }
        names.extend(aliases_of(&name));
        next = link_target(&name, &mut names);
    }
    if let Ok(real) = std::fs::canonicalize(file) {
        names.insert(real);
    }
    names
}

/// The other names of `name` in [`names_of`]: each link on the way to it, and the file of its
/// name in the directory its parent's links lead to.
fn aliases_of(name: &Path) -> Vec<PathBuf> {
    let mut aliases = Vec::new();
    // Each link on the way to the name is a name too: a state directory that is a link,
    // pointed elsewhere, changes the file the record is, though the record itself is no link.
    // The file the kernel opens for the name is one as well, also while its directory is
    // missing.
    if name.is_absolute()
        && let Ok(stepwise) = slopvac_fs::resolve_stepwise(Path::new("/"), name)
    {
        aliases.extend(stepwise.followed);
        aliases.push(stepwise.path);
    }
    if let (Some(parent), Some(base)) = (name.parent(), name.file_name())
        && let Ok(real) = std::fs::canonicalize(parent)
    {
        aliases.push(real.join(base));
    }
    aliases
}

/// The path that the link `name` points to, `None` when `name` is no link, with each link on
/// the way to that path added to `names`: pointing one elsewhere changes the file the record
/// is. A relative target starts in the directory the link is in on disk, and each link on the
/// way is followed before a `..` after it applies, as the kernel resolves the path: through a
/// linked parent, or a link inside the target, `..` leaves the real directory, not the link.
/// The last component is not followed here; the next turn of the loop in [`names_of`] reads
/// it.
fn link_target(name: &Path, names: &mut BTreeSet<PathBuf>) -> Option<PathBuf> {
    let target = std::fs::read_link(name).ok()?;
    let joined = name.parent().unwrap_or(Path::new("")).join(&target);
    Some(
        match slopvac_fs::resolve_stepwise(Path::new("/"), &joined) {
            Ok(stepwise) if joined.is_absolute() => {
                names.extend(stepwise.followed);
                stepwise.path
            }
            _ => slopvac_fs::lexical_normalize(&joined),
        },
    )
}

fn notice_key(notice: &Notice) -> (String, String) {
    (notice.code.to_string(), notice.message.as_str().to_owned())
}

/// The notice that `config` names `[hooks]`, which the language server does not run, keyed to
/// show once for each config.
fn hooks_notice(config: &LoadedConfig) -> Option<Keyed> {
    let notice = hooks_notice_text()?;
    let (code, message) = notice_key(&notice);
    let key = (
        code,
        format!("{message}\u{0}{}", config_file(config).display()),
    );
    Some((key, notice))
}

/// The code of the hooks notice, the part of its key that marks it.
fn hooks_notice_code() -> Option<String> {
    hooks_notice_text().map(|notice| notice_key(&notice).0)
}

/// The notice that a config names `[hooks]`.
fn hooks_notice_text() -> Option<Notice> {
    let message = slopvac_model::NoticeMessage::try_from_catalog(
        &crate::rule_catalog::messages::RuleCatalogNotice::HooksNotInLsp,
    )
    .ok()?;
    Some(Notice::from_catalog(
        slopvac_model::NoticeLevel::Info,
        message,
    ))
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

    /// The presets that each config read of the project loads with: the core ones, unless a
    /// test gave others.
    #[cfg(test)]
    fn presets(&self) -> &dyn Presets {
        match self.presets.get() {
            Some(presets) => presets.as_ref(),
            None => lint_settings::presets(),
        }
    }

    /// The presets that each config read of the project loads with: the core ones.
    #[cfg(not(test))]
    #[expect(clippy::unused_self, reason = "the test build reads the project")]
    fn presets(&self) -> &dyn Presets {
        lint_settings::presets()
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

    /// Start a new epoch after the files `changed` changed, and drop what they invalidate
    /// (see [`Ready::reset`]); with no file named, everything but the core catalogue. Then
    /// check the config of the directory the server runs in and the config of the folder of
    /// each path in `open`, the documents open now, and build the catalogue of each. The
    /// folders come from the open documents each time, so a full cache forgets none, and a
    /// closed document leaves none behind. It returns the warnings about those configs and
    /// each one that fails.
    fn load(&self, changed: &[PathBuf], open: &[String]) -> (u64, Vec<Notice>, Vec<ConfigFailure>) {
        let mut active: BTreeSet<PathBuf> = open
            .iter()
            .map(|path| self.locate(Path::new(path)).1)
            .collect();
        active.insert(self.root.clone());
        let needs_core = !matches!(self.loaded().state, State::Ready(_));
        let core = needs_core.then(|| Catalog::load_for(Purpose::Match));
        let epoch = self.begin(changed, core);
        // One discovery for the whole reload: folders that share a config read it once, and
        // a failure shows once for each file, kept before its text is copied. The stamped
        // read of each config is shared the same way.
        let discovery = Discovery::new(self.presets());
        let mut stamped = BTreeMap::new();
        let mut failures = Vec::new();
        for dir in &active {
            self.load_dir(epoch, dir, &discovery, &mut stamped, &mut failures);
        }
        let mut loaded = self.loaded();
        match &mut loaded.state {
            State::Ready(ready) => {
                // A lint under this epoch may have built a catalogue that failed too.
                for failure in ready.failures.drain(..) {
                    if !failures.iter().any(|f| f.path == failure.path) {
                        failures.push(failure);
                    }
                }
                (epoch, ready.take_pending(), failures)
            }
            State::Failed(_) => (epoch, Vec::new(), failures),
        }
    }

    /// The first step of [`Self::load`]: a new epoch, with what `changed` leaves of the last
    /// one. `core` is a fresh core catalogue, when the last load did not have one.
    fn begin(&self, changed: &[PathBuf], core: Option<Result<Catalog, CliError>>) -> u64 {
        let mut loaded = self.loaded();
        let loaded = &mut *loaded;
        loaded.epoch += 1;
        // A client can name a state file by the real path of a linked state directory, or of
        // the file it links to.
        let state_names: BTreeSet<PathBuf> = self
            .plugin_state
            .iter()
            .flat_map(|file| names_of(file))
            .collect();
        let previous = std::mem::replace(&mut loaded.state, State::Failed(String::new()));
        loaded.state = match (previous, core) {
            (State::Ready(mut ready), _) => {
                // The names watched until now count too: once the file a state file links to
                // is gone, its name resolves no more, and a change under it still concerns the
                // state.
                let mut aliases = std::mem::take(&mut loaded.state_names);
                aliases.extend(state_names.iter().cloned());
                ready.reset(changed, &aliases);
                State::Ready(ready)
            }
            (State::Failed(_), Some(Ok(core))) => {
                State::Ready(Box::new(Ready::new(Arc::new(core))))
            }
            (State::Failed(_), Some(Err(error))) => State::Failed(error.message),
            (State::Failed(why), None) => State::Failed(why),
        };
        let mut dependencies = state_names.clone();
        loaded.state_names = state_names;
        // A kept catalogue keeps the stamps of what it read; every other file to watch is
        // stamped now, before this load reads it.
        let mut stamps = BTreeMap::new();
        if let State::Ready(ready) = &loaded.state {
            for (_, built) in ready.catalogs.iter() {
                dependencies.extend(built.watched.iter().cloned());
                stamps.extend(built.inputs.clone());
            }
        }
        for file in &dependencies {
            if !stamps.contains_key(file) {
                stamps.insert(file.clone(), lsp_stamp::stamp(file));
            }
        }
        loaded.dependencies = dependencies;
        loaded.stamps = stamps;
        loaded.epoch
    }

    /// Read the config of `dir` under `epoch` through `discovery` and build its catalogue,
    /// and add the failure of either to `failures`, unless one for the same file is there. A
    /// folder that is gone, with whatever was open in it, is no failure, unless it is the one
    /// the server runs in. `stamped` holds the stamped reads of this reload, by config.
    fn load_dir(
        &self,
        epoch: u64,
        dir: &Path,
        discovery: &Discovery<'_>,
        stamped: &mut BTreeMap<ConfigKey, ConfigRead>,
        failures: &mut Vec<ConfigFailure>,
    ) {
        let known =
            |failures: &[ConfigFailure], path: &Path| failures.iter().any(|f| f.path == path);
        // A config whose files keep changing while it is read is read again at the next lint.
        let Some(found) = self.read_in_reload(dir, discovery, stamped) else {
            return;
        };
        let found = match found {
            Ok(found) => found,
            Err(FailedRead {
                error: ConfigError::Io { file: None, .. },
                ..
            }) if dir != self.root => return,
            Err(failed) => {
                self.remember(epoch, dir, Err(&failed));
                let error = &failed.error;
                if !known(failures, &self.failure_path(error)) {
                    failures.push(self.failure_of(error).shown());
                }
                return;
            }
        };
        self.remember(epoch, dir, Ok(found.as_ref()));
        // The failure is returned here as well as queued for the server, so a drain of the
        // queue while the reload runs cannot take it from the reload.
        // The built-in rules may not have loaded, which the state reports.
        if let Ok(Some((_, built))) = self.catalog(epoch, found.as_ref())
            && let Err(failure) = &built.catalog
            && !known(failures, &failure.path)
        {
            failures.push(failure.shown());
        }
    }

    /// The stamped read of the config of `dir` in a reload: the one that an earlier folder of
    /// the reload made of the config `discovery` finds for `dir`, else a new one
    /// ([`read_stamped`]), kept in `stamped` for the folders after it. Only a read that began
    /// after its files were stamped is kept; the read of `discovery` is never one.
    fn read_in_reload(
        &self,
        dir: &Path,
        discovery: &Discovery<'_>,
        stamped: &mut BTreeMap<ConfigKey, ConfigRead>,
    ) -> Option<Result<Option<ConfigRead>, FailedRead>> {
        let first = discovery.nearest(dir);
        if let Ok(Some(config)) = &first
            && let Some(read) = stamped.get(&ConfigKey::of(Some(config)))
        {
            return Some(Ok(Some(read.clone())));
        }
        let found = read_stamped(self.presets(), dir, first);
        if let Some(Ok(Some(read))) = &found {
            stamped.insert(ConfigKey::of(Some(&read.config)), read.clone());
        }
        found
    }

    /// Keep what reading the config of `dir` found, unless a reload ran since `epoch`: the
    /// config in the cache and its files on the watch list, or, for a read that failed, the
    /// files it read and the file its failure shows on. A read that succeeds after one that
    /// failed, or fails on another file than the one before it, queues the file of the earlier
    /// failure to be cleared, unless the failed read of another folder still shows on it, and
    /// drops that failure from the queue (config.md, section 2.2).
    fn remember(&self, epoch: u64, dir: &Path, found: Result<Option<&ConfigRead>, &FailedRead>) {
        let stamps = match found {
            Ok(read) => read.map_or_default(|read| Stamps::clone(&read.stamps)),
            Err(failed) => failed.stamps.clone(),
        };
        let found = found.map_err(|failed| &failed.error);
        let Some(mut loaded) = self.current(epoch) else {
            return;
        };
        let loaded = &mut *loaded;
        loaded.watch(stamps);
        let State::Ready(ready) = &mut loaded.state else {
            return;
        };
        let displaced = match found {
            Ok(config) => {
                ready.configs.insert(dir.to_path_buf(), config.cloned());
                ready.read_failed.remove(dir)
            }
            Err(error) => {
                let gone = matches!(error, ConfigError::Io { file: None, .. }) && dir != self.root;
                if gone {
                    return;
                }
                let path = self.failure_path(error);
                ready
                    .read_failed
                    .insert(dir.to_path_buf(), path.clone())
                    .filter(|earlier| *earlier != path)
            }
        };
        if let Some(file) = displaced {
            ready.release(file);
        }
    }

    /// The catalogue of `config`, built when the project has none for it: the core one for
    /// the core defaults. A catalogue built under `epoch` joins the cache while that epoch is
    /// current, its warnings and its failure are queued for the server, and its files join
    /// the watch list.
    ///
    /// A catalogue is the decision of what each plugin of the config may load, so it is never
    /// used while a file it read differs from what the file held when its build began. A
    /// cached one is compared with the disk at each use while the client's watch covers any
    /// file it read no more ([`Loaded::covered`]), and a new one before it joins the cache.
    /// One that differs is dropped with every directory's config, since the file can be a
    /// config file, and the answer is `None`: the caller reads the config again.
    ///
    /// # Errors
    /// Why the built-in rules did not load.
    fn catalog(
        &self,
        epoch: u64,
        config: Option<&ConfigRead>,
    ) -> Result<Option<(ConfigKey, Arc<Built>)>, LintError> {
        let key = ConfigKey::of(config.map(|read| &*read.config));
        let (core, cached) = self.cached_catalog(&key)?;
        if let Some((built, covered)) = cached {
            // Compared without the lock, so a lint goes on meanwhile.
            if covered || lsp_stamp::changed(&built.inputs).is_empty() {
                return Ok(Some((key, built)));
            }
            self.drop_stale(&key, Some(&built));
            return Ok(None);
        }
        let Some(config) = config else {
            return Ok(Some((key, Arc::new(Built::core(&core)))));
        };
        let (built, notices) = self.build(epoch, &core, config);
        #[cfg(test)]
        self.paused_at(Stage::CatalogBuilt);
        if !lsp_stamp::changed(&built.inputs).is_empty() {
            self.drop_stale(&key, None);
            return Ok(None);
        }
        let built = Arc::new(built);
        let Some(mut loaded) = self.current(epoch) else {
            return Ok(Some((key, built)));
        };
        let loaded = &mut *loaded;
        let State::Ready(ready) = &mut loaded.state else {
            return Ok(Some((key, built)));
        };
        if let Some(existing) = ready.catalogs.get(&key) {
            return Ok(Some((key, Arc::clone(existing))));
        }
        for (shown, notice) in notices {
            if ready.notified.insert(shown.clone()) {
                ready.pending.push(Pending {
                    key: key.clone(),
                    watched: built.watched.clone(),
                    plugins: built.plugins,
                    keyed: (shown, notice),
                });
            }
        }
        ready.track_failure(&key, &built.catalog);
        if let Some(evicted) = ready
            .catalogs
            .insert_evicting(key.clone(), Arc::clone(&built))
        {
            ready.forget(&BTreeSet::from([evicted]));
        }
        Ok(Some((key, built)))
    }

    /// The core catalogue and the cached catalogue of `key`, if any, with whether the
    /// acknowledged watch covers every file it read ([`Self::catalog`]).
    ///
    /// # Errors
    /// Why the built-in rules did not load.
    fn cached_catalog(&self, key: &ConfigKey) -> Result<(Arc<Catalog>, Option<Cached>), LintError> {
        let loaded = self.loaded();
        let ready = match &loaded.state {
            State::Ready(ready) => ready,
            State::Failed(why) => return Err(LintError(why.clone())),
        };
        let cached = ready.catalogs.get(key).map(|built| {
            let covered = built
                .inputs
                .keys()
                .all(|file| loaded.covered.contains(file));
            (Arc::clone(built), covered)
        });
        Ok((Arc::clone(&ready.core), cached))
    }

    /// Drop what a catalogue of `key` whose files changed since its build began leaves: the
    /// cached catalogue `stale`, with its engines and probes, when the cache still holds that
    /// very one, and the config of every directory, which may have read the file that changed.
    fn drop_stale(&self, key: &ConfigKey, stale: Option<&Arc<Built>>) {
        let mut loaded = self.loaded();
        let State::Ready(ready) = &mut loaded.state else {
            return;
        };
        if let Some(stale) = stale
            && ready
                .catalogs
                .get(key)
                .is_some_and(|built| Arc::ptr_eq(built, stale))
        {
            ready.forget(&BTreeSet::from([key.clone()]));
        }
        ready.configs = Bounded::new(MAX_CONFIGS);
    }

    /// The catalogue of `config` over the built-in rules of `core`, and its warnings.
    fn build(&self, epoch: u64, core: &Catalog, read: &ConfigRead) -> (Built, Vec<Keyed>) {
        let config = &*read.config;
        // The lock pins the plugins the config lists, so a change to it loads them again. It is
        // the lock the load reads: under the root that holds the lock of the config's list,
        // which for a list it keeps from the project config above is that config's root.
        let mut lock = BTreeSet::new();
        watch_all(
            &mut lock,
            &[config
                .plugins_root()
                .join(slopvac_plugins::update::LOCK_PATH)],
        );
        let mut watched: BTreeSet<PathBuf> = read.stamps.keys().cloned().collect();
        watched.extend(lock.iter().map(|file| slopvac_fs::lexical_normalize(file)));
        let plugins = RunPlugins::of(Some(config), None).is_ok_and(|plugins| !plugins.is_empty());
        // The config files keep the stamps of the read that parsed them. The rest are stamped
        // before the load reads them, so a change from here on differs from the stamp.
        let mut files = watched.clone();
        if plugins {
            files.extend(self.plugin_state.iter().flat_map(|file| names_of(file)));
        }
        files.retain(|file| !read.stamps.contains_key(file));
        let mut inputs = lsp_stamp::stamps(&files);
        inputs.extend(Stamps::clone(&read.stamps));
        // The files join the watch list as the build begins, so the check after a watch the
        // client took covers a build that runs meanwhile.
        if let Some(mut loaded) = self.current(epoch) {
            loaded.watch(inputs.clone());
        }
        match self.load_catalog(core, config) {
            Ok((catalog, set, notices)) => (
                Built {
                    catalog: Ok(Arc::new(catalog)),
                    set,
                    watched,
                    plugins,
                    inputs,
                },
                notices,
            ),
            Err(failure) => (
                Built {
                    catalog: Err(Arc::from(failure)),
                    set: None,
                    watched,
                    plugins,
                    inputs,
                },
                Vec::new(),
            ),
        }
    }

    /// The plugins of `config`, loaded through the lock, the store and the trust answers that
    /// `slopvac lint` reads (config.md, section 1.3.5), over the built-in rules of `core`,
    /// with the plugin set they came from and the warnings about `config`. The language
    /// server ignores `[hooks]` in 3.0 and says so once for each config that names them
    /// (config.md, section 1.3.4).
    fn load_catalog(
        &self,
        core: &Catalog,
        config: &LoadedConfig,
    ) -> Result<(Catalog, Option<SetKey>, Vec<Keyed>), Box<LoadFailure>> {
        let fallback = |error: CliError| {
            Box::new(LoadFailure {
                error,
                path: self.plugins_file(Some(config)),
                position: None,
            })
        };
        // The language server has no run root, so no config grants a variable
        // (config.md, section 1.3.1).
        let plugins = RunPlugins::of(Some(config), None).map_err(fallback)?;
        let names_hooks = plugins.has_hooks();
        let plugins = plugins.without_hooks();
        let (synced, lock) = plugins
            .load_locked(
                &lint_settings::declared_contexts(),
                &core.built_in(),
                Purpose::Match,
            )
            .map_err(|refused| fallback(*refused.error))?;
        let set = lock.map(|lock| {
            let root = std::fs::canonicalize(plugins.root())
                .unwrap_or_else(|_| plugins.root().to_path_buf());
            SetKey::of(root, &lock)
        });
        let catalog = core.share_core().with_synced(synced);
        let mut notices: Vec<Keyed> = lint_settings::validate_located(config, &catalog)
            .map_err(|located| Box::new(self.located_failure(config, *located)))?
            .into_iter()
            .map(|notice| (notice_key(&notice), notice))
            .collect();
        if names_hooks {
            notices.extend(hooks_notice(config));
        }
        Ok((catalog, set, notices))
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
                .and_then(|d| FailurePosition::of(&rejected.text, d.span.start)),
            ConfigError::Io { .. } | ConfigError::TooLarge { .. } => None,
        };
        LoadFailure {
            error: config_error(err, &self.root),
            path: self.failure_path(err),
            position,
        }
    }

    /// The file a config error shows on.
    fn failure_path(&self, err: &ConfigError) -> PathBuf {
        err.source_file()
            .map_or_else(|| self.root.join("slopvac.toml"), Path::to_path_buf)
    }

    /// The config that applies to the files in `dir`: the nearest one, else none, so a buffer
    /// with no config on its path gets the core defaults, as a file does in a lint run. It is
    /// read with the stamps of its files taken before that read ([`read_stamped`]).
    ///
    /// # Errors
    /// Why the config did not load, or that its files kept changing while it was read.
    fn config_in(&self, dir: &Path, epoch: u64) -> Result<Option<ConfigRead>, LintError> {
        if let State::Ready(ready) = &self.loaded().state
            && let Some(found) = ready.configs.get(dir)
        {
            return Ok(found.clone());
        }
        let presets = self.presets();
        let Some(found) = read_stamped(presets, dir, nearest(presets, dir)) else {
            return Err(LintError(slopvac_messages::render(
                &crate::lint_messages::LspLintReason::InputsChanged,
            )));
        };
        #[cfg(test)]
        self.paused_at(Stage::ConfigRead);
        // A reload that ran meanwhile keeps nothing of an answer for the old config.
        self.remember(epoch, dir, found.as_ref().map(Option::as_ref));
        if let Err(failed) = &found {
            self.queue_failure(epoch, dir, &failed.error);
        }
        found.map_err(|failed| LintError(config_error(&failed.error, &self.root).message))
    }

    /// Queue the failure of reading the config of `dir` under `epoch` for the server, which
    /// shows it on the file that failed, as a reload shows it ([`Self::load_dir`]): once for
    /// each file, unless a reload ran since `epoch`. A folder that is gone is no failure,
    /// unless it is the one the server runs in.
    fn queue_failure(&self, epoch: u64, dir: &Path, error: &ConfigError) {
        if matches!(error, ConfigError::Io { file: None, .. }) && dir != self.root {
            return;
        }
        let path = self.failure_path(error);
        let Some(mut loaded) = self.current(epoch) else {
            return;
        };
        if let State::Ready(ready) = &mut loaded.state
            && !ready.failures.iter().any(|f| f.path == path)
        {
            ready.failures.push(self.failure_of(error).shown());
        }
    }

    /// Where the document at `path` sits: its canonical path, link resolved, and the directory
    /// the config search starts in. A buffer that was never saved has no file, and its folder
    /// may not exist either, but its path still selects the `[[overrides]]` and `[[genres]]`
    /// blocks: the search then starts in the nearest directory above it that exists. Outside
    /// any existing directory, the project root stands in.
    fn locate(&self, path: &Path) -> (PathBuf, PathBuf) {
        // The server names a local file by its absolute path, and any other buffer by its
        // uri, such as `untitled:/draft.md`: that is no path on disk, and a folder named like
        // its scheme must not give it a config.
        if !path.is_absolute() {
            return (path.to_path_buf(), self.root.clone());
        }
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
        (path, text): (&str, &str),
        scope: &Scope,
        config: &LoadedConfig,
        rel: &Path,
        roots: &[PathBuf],
    ) -> Detected {
        let none = Detected {
            genre: None,
            preparsed: None,
        };
        let kind = slopvac_lsp::buffer_kind(path);
        let Some(probe) = self.probe(epoch, scope, config, rel, roots) else {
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

    /// The probe engine of `config` under the catalogue of `scope`, built once for each
    /// config, plugin set and set of RST roots.
    fn probe(
        &self,
        epoch: u64,
        scope: &Scope,
        config: &LoadedConfig,
        rel: &Path,
        roots: &[PathBuf],
    ) -> Option<Arc<EngineLinter>> {
        let key = (scope.key.clone(), scope.set.clone(), roots.to_vec());
        if let State::Ready(ready) = &self.loaded().state
            && let Some(found) = ready.probes.get(&key)
        {
            return Some(Arc::clone(found));
        }
        let catalog = &scope.catalog;
        let settings = probe_settings(catalog, config, rel, &Overrides::default()).ok()?;
        let built =
            crate::rule_catalog::engine(catalog.context(), catalog.shared_sets(), settings).ok()?;
        let built = self.rooted(built, roots.to_vec());
        let probe = Arc::new(EngineLinter::from_engine(built, HashMap::new()));
        #[cfg(test)]
        self.paused_at(Stage::ProbeBuilt);
        let mut loaded = self.current(epoch)?;
        if let State::Ready(ready) = &mut loaded.state
            && ready.holds(scope)
        {
            ready.probes.insert(key, Arc::clone(&probe));
        }
        Some(probe)
    }

    fn resolve_settings(&self, path: &str, text: &str, epoch: u64) -> Result<Resolved, LintError> {
        let shown = |e: CliError| LintError(e.message);
        let file = Path::new(path);
        let (absolute, dir) = self.locate(file);
        let roots = self.rst_roots(file, &dir);
        let (config, scope) = self.configured(&dir, epoch)?;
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
        // The buffer is read and its genre chosen first. The layers carry the path into their
        // diagnostics and into the location of a refused value, so they get it relative to
        // the root (policies.md, section 1.7).
        let shown_path = slopvac_fs::display_under_root(file, &self.root);
        let kind = slopvac_lsp::buffer_kind(path);
        let blocks = DocumentBlocks::read(text, &shown_path, kind, config.as_deref());
        let detected = self.detected_genre(epoch, (path, text), &scope, config_ref, &rel, &roots);
        let layers = DocumentLayers::from_blocks(&blocks).with_detected_genre(detected.genre);
        // A front matter name that lint refuses stops the document here too, as an unknown
        // genre does. The notice of an unknown rule id has no place in an editor.
        lint_settings::validate_front_matter(&blocks, &scope.catalog, &self.root).map_err(shown)?;
        let engine = self.engine(epoch, &scope, config_ref, &rel, &layers, roots)?;
        Ok(Resolved {
            engine,
            relative: config.as_ref().map(|_| rel_text(&rel)),
            genre: declared_genre(&read_block_under(text, path, kind, config.as_deref())),
            preparsed: detected.preparsed,
        })
    }

    /// The catalogue of `config`, or why it did not load; `None` when it was stale
    /// ([`Self::catalog`]).
    fn scope(&self, epoch: u64, config: Option<&ConfigRead>) -> Result<Option<Scope>, LintError> {
        let Some((key, built)) = self.catalog(epoch, config)? else {
            return Ok(None);
        };
        match &built.catalog {
            Ok(catalog) => Ok(Some(Scope {
                key,
                set: built.set.clone(),
                catalog: Arc::clone(catalog),
            })),
            Err(failure) => Err(LintError(failure.error.message.clone())),
        }
    }

    /// The config of the files in `dir` and its catalogue. A catalogue whose files changed
    /// since its build began is not used ([`Self::catalog`]): the config is read again and
    /// the catalogue built again, once. A lint whose second build is stale as well fails, and
    /// leaves nothing cached of either build.
    fn configured(
        &self,
        dir: &Path,
        epoch: u64,
    ) -> Result<(Option<Arc<LoadedConfig>>, Scope), LintError> {
        for _ in 0..2 {
            let config = self.config_in(dir, epoch)?;
            if let Some(scope) = self.scope(epoch, config.as_ref())? {
                return Ok((config.map(|read| read.config), scope));
            }
        }
        Err(LintError(slopvac_messages::render(
            &crate::lint_messages::LspLintReason::InputsChanged,
        )))
    }

    /// The engine for the settings that `config` and `layers` give the document at `rel`,
    /// under the catalogue of `scope`, built once for each config, plugin set, settings,
    /// terms entries and set of RST `roots`.
    fn engine(
        &self,
        epoch: u64,
        scope: &Scope,
        config: &LoadedConfig,
        rel: &Path,
        layers: &DocumentLayers,
        roots: Vec<PathBuf>,
    ) -> Result<Arc<EngineLinter>, LintError> {
        let shown = |e: CliError| LintError(e.message);
        let catalog = &scope.catalog;
        let (settings, terms, key) =
            settings_for(catalog, config, rel, &Overrides::default(), layers).map_err(shown)?;
        // The terms files are read here. The entries they declare, the pattern sources among
        // them, are part of the key, so a changed terms file never reuses an engine built for
        // the old entries. The patterns compile only when no engine is cached under the key.
        let declared =
            lint_terms::read_declared(&terms, &TermsFile::load, &self.root).map_err(shown)?;
        // The engine's RST adapter is told the roots, so they are part of its key.
        let key = (
            scope.key.clone(),
            scope.set.clone(),
            format!("{key}{declared:?}{roots:?}"),
        );
        if let State::Ready(ready) = &self.loaded().state
            && let Some(engine) = ready.engines.get(&key)
        {
            return Ok(Arc::clone(engine));
        }
        let entries = declared
            .compile(&terms, &self.root, slopvac_engine::MAX_TERM_PATTERN_BYTES)
            .map_err(shown)?;
        let sets = catalog.shared_sets();
        let reasons = slopvac_lsp::exception_names(sets.iter().map(Arc::as_ref));
        let built = lint_terms::build_with_entries(
            catalog.context(),
            sets,
            settings,
            &terms,
            entries,
            &self.root,
        )
        .map_err(shown)?;
        let slow: Vec<Notice> = built
            .slow_term_patterns()
            .iter()
            .map(slopvac_engine::SlowTermPattern::notice)
            .collect();
        let built = self.rooted(built, roots);
        let engine = Arc::new(EngineLinter::from_engine(built, reasons));
        #[cfg(test)]
        self.paused_at(Stage::EngineBuilt);
        let Some(mut loaded) = self.current(epoch) else {
            return Ok(engine);
        };
        let State::Ready(ready) = &mut loaded.state else {
            return Ok(engine);
        };
        if let Some(existing) = ready.engines.get(&key) {
            return Ok(Arc::clone(existing));
        }
        if ready.holds(scope) {
            ready.engines.insert(key, Arc::clone(&engine));
            // A slow terms pattern warns once for each config load, whatever the documents
            // and settings groups that build an engine with it; a change of its terms file
            // drops the mark with the engine, so a rebuilt engine warns again.
            let mut watched = BTreeSet::new();
            watch_all(&mut watched, &terms.files);
            for notice in slow {
                let shown = notice_key(&notice);
                if ready.notified.insert(shown.clone()) {
                    ready.pending.push(Pending {
                        key: scope.key.clone(),
                        watched: watched.clone(),
                        plugins: false,
                        keyed: (shown, notice),
                    });
                }
            }
        }
        Ok(engine)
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

    fn reload(&self, changed: &[PathBuf], open: &[String]) -> Reloaded {
        let (load, notices, failures) = self.project.load(changed, open);
        Reloaded::new(notices, failures).at_load(load)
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
            State::Ready(ready) => ready.take_pending(),
            State::Failed(_) => Vec::new(),
        }
    }

    fn reconcile(&self, covered: &[PathBuf]) -> Vec<PathBuf> {
        // Compared without the lock, so a lint goes on meanwhile. A file that two cached
        // builds read keeps one stamp in the watch list, so each build compares its own too.
        let (stamps, builds) = {
            let loaded = self.project.loaded();
            let builds: Vec<Arc<Built>> = match &loaded.state {
                State::Ready(ready) => ready.catalogs.iter().map(|(_, b)| Arc::clone(b)).collect(),
                State::Failed(_) => Vec::new(),
            };
            (loaded.stamps.clone(), builds)
        };
        let changed: BTreeSet<PathBuf> = builds
            .iter()
            .flat_map(|built| lsp_stamp::changed(&built.inputs))
            .chain(lsp_stamp::changed(&stamps))
            .collect();
        // A changed file stays uncovered: until the reload for it drops what read it, a lint
        // compares that with the disk.
        self.project.loaded().covered = covered
            .iter()
            .filter(|file| !changed.contains(*file))
            .cloned()
            .collect();
        changed.into_iter().collect()
    }

    fn uncover(&self) {
        self.project.loaded().covered.clear();
    }

    fn take_failures(&self) -> Drained {
        let mut loaded = self.project.loaded();
        let loaded = &mut *loaded;
        match &mut loaded.state {
            State::Ready(ready) => Drained::new(loaded.epoch, std::mem::take(&mut ready.failures))
                .with_cleared(std::mem::take(&mut ready.cleared)),
            State::Failed(_) => Drained::new(loaded.epoch, Vec::new()),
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
            .as_ref()
            .map_or_else(Policy::core, |read| Policy::from_config(&read.config));
        slopvac_lsp::FrontMatterCheck::new(policy).check(path, text)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::time::Duration;

    use super::*;
    use slopvac_lsp::test_support::file_uri;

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
        assert!(server.failures.is_empty(), "a project");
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

    /// The scope of the core defaults, which reads no file, so no change makes it stale.
    fn core_scope(project: &Project, epoch: u64) -> Scope {
        project
            .scope(epoch, None)
            .expect("the core catalogue")
            .expect("no file to change")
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
            (path, "# Notes\n\nText.\n"),
            &core_scope(&project, epoch),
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
            (&path, SLOPPY),
            &core_scope(&project, epoch),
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

    /// An indented `# Release notes` is a heading only in MDX, where it scores the `change-comms`
    /// heading signal (3, the minimum), and that genre turns the history rule off. The
    /// extension decides the kind whatever its case, as discovery in `slopvac lint` reads it.
    const MDX_CHANGELOG: &str =
        "    # Release notes\n\nThe retry loop landed in commit 3f9a2c1 after the outage.\n";

    #[test]
    fn an_upper_case_mdx_buffer_gets_the_genre_of_mdx() {
        let (_dir, root, server) = nested_project();
        let project = Arc::clone(&server.linter.project);
        let epoch = project.epoch().expect("a loaded project");
        let config = LoadedConfig::without_files(root.clone());
        let detected = project.detected_genre(
            epoch,
            ("doc.MDX", MDX_CHANGELOG),
            &core_scope(&project, epoch),
            &config,
            Path::new("doc.MDX"),
            std::slice::from_ref(&root),
        );
        assert_eq!(
            detected.genre.map(|g| g.id.as_str().to_owned()).as_deref(),
            Some("change-comms")
        );
    }

    /// A `# Release notes` line is a heading only when the buffer is read as Markdown, where it
    /// scores the `change-comms` heading signal (3, the minimum). An HTML read makes every
    /// line a paragraph and scores no heading, so the buffer gets the default genre.
    const HTML_CHANGELOG: &str = "# Release notes\n\n<p>The retry loop landed.</p>\n";

    #[test]
    fn an_html_buffer_gets_the_genre_of_html() {
        let (_dir, root, server) = nested_project();
        let project = Arc::clone(&server.linter.project);
        let epoch = project.epoch().expect("a loaded project");
        let config = LoadedConfig::without_files(root.clone());
        let detected = project.detected_genre(
            epoch,
            ("doc.html", HTML_CHANGELOG),
            &core_scope(&project, epoch),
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
            linter.reload(&[], &[document.display().to_string()]);
            proceed.send(()).unwrap();
            // It read the config before the edit, so what it saw is out of date.
            assert!(!early.join().unwrap());
        });
        *project.pause.lock().unwrap() = None;
        assert!(lexicon_found(&linter, &document));
    }

    /// A config file that changes while its first read is in progress, which no event reports,
    /// is not certified by a stamp taken after that read: the stamps the catalogue carries
    /// predate the read, so the lint reads the config again and follows the disk, and so does
    /// the next one.
    #[test]
    fn a_config_that_changed_while_it_was_read_is_read_again() {
        let (_dir, root, server) = nested_project();
        let config = root.join("sub/slopvac.toml");
        std::fs::write(&config, "schema_version = 3\n").unwrap();
        let linter = server.linter;
        let project = Arc::clone(&linter.project);
        let document = root.join("sub/a.md");
        let (reached, proceed) = pause_at(&project, Stage::ConfigRead);
        std::thread::scope(|scope| {
            let lint = scope.spawn(|| lexicon_found(&linter, &document));
            // The lookup has read the nested config, which leaves the lexicon on.
            reached.recv_timeout(WAIT).unwrap();
            std::fs::write(&config, LEXICON_OFF).unwrap();
            *project.pause.lock().unwrap() = None;
            proceed.send(()).unwrap();
            assert!(
                !lint.join().unwrap(),
                "the lint used the config it read first"
            );
        });
        assert!(!lexicon_found(&linter, &document));
    }

    /// A failed read of an extended file that no watch covers yet, repaired before the stamp
    /// of that file is taken, still differs at the check after the client takes the watch:
    /// the stamps of a failed read predate a read that failed too, so the client's answer to
    /// the watch, with no file event, reloads, and the open document is published again with
    /// its finding in place of `lsp-lint-incomplete` (slopvac-kjzt.38).
    #[test]
    fn an_extended_file_repaired_after_a_failed_read_is_reloaded_at_the_watch_check() {
        let (_dir, root, server) = nested_project();
        let base = root.join("base.toml");
        std::fs::write(&base, "this is not [ toml\n").unwrap();
        std::fs::write(
            root.join("sub/slopvac.toml"),
            "schema_version = 3\nextends = [\"../base.toml\"]\n",
        )
        .unwrap();
        let project = Arc::clone(&server.linter.project);
        let session = Session::start(server);
        let (reached, proceed) = pause_at(&project, Stage::ConfigRead);
        let document = root.join("sub/a.md");
        session.open(&document);
        // The lookup failed on the extended file and has not stamped what it read.
        reached.recv_timeout(WAIT).unwrap();
        std::fs::write(&base, "schema_version = 3\n").unwrap();
        *project.pause.lock().unwrap() = None;
        proceed.send(()).unwrap();
        let watches_base = |m: &serde_json::Value| {
            m["method"] == "client/registerCapability"
                && m["params"]["registrations"][0]["registerOptions"]["watchers"]
                    .as_array()
                    .is_some_and(|w| {
                        w.iter()
                            .any(|w| w["globPattern"] == base.display().to_string())
                    })
        };
        let frames = session.until(&watches_base);
        let doc = file_uri(&document);
        assert_eq!(codes_on(&frames, &doc), [["lsp-lint-incomplete"]]);

        // The answer is the only news of the repair: no file event follows it. It is handled
        // before the next document opens, and the one lint worker takes its jobs in order, so
        // the reload's lint of the open document is published before the new document's.
        session.respond(frames.last().unwrap());
        let barrier = root.join("b.md");
        session.open(&barrier);
        let barrier = file_uri(&barrier);
        let frames = session.until(&|m| published_on(m, &barrier));
        let relinted = codes_on(&frames, &doc);
        assert!(
            relinted
                .iter()
                .any(|codes| codes.iter().any(|c| c == LEXICON)),
            "{relinted:?}"
        );
        assert!(
            !relinted
                .iter()
                .flatten()
                .any(|c| c == "lsp-lint-incomplete"),
            "{relinted:?}"
        );
        session.finish();
    }

    /// A client of the language server over an in-memory connection, which offers a watch.
    struct Session {
        client: lsp_server::Connection,
        serving: std::thread::JoinHandle<Result<slopvac_lsp::Exit, slopvac_lsp::ServerError>>,
    }

    impl Session {
        /// Serve `server` and finish the handshake, taking the first watch registration.
        fn start(server: ProjectServer) -> Self {
            let (server_side, client) = lsp_server::Connection::memory();
            let serving = std::thread::spawn(move || server.into_server().serve(&server_side));
            let session = Self { client, serving };
            session.send(lsp_server::Message::Request(lsp_server::Request::new(
                lsp_server::RequestId::from(1),
                "initialize".to_owned(),
                serde_json::json!({"processId": null, "rootUri": null, "capabilities": {
                    "workspace": {"didChangeWatchedFiles": {"dynamicRegistration": true}}}}),
            )));
            session.notify("initialized", serde_json::json!({}));
            let first = session.until(&|m| m["method"] == "client/registerCapability");
            session.respond(first.last().unwrap());
            session
        }

        fn send(&self, message: lsp_server::Message) {
            self.client.sender.send(message).unwrap();
        }

        fn notify(&self, method: &str, params: serde_json::Value) {
            self.send(lsp_server::Message::Notification(
                lsp_server::Notification::new(method.to_owned(), params),
            ));
        }

        /// Accept the server's request `request`.
        fn respond(&self, request: &serde_json::Value) {
            let id: lsp_server::RequestId = serde_json::from_value(request["id"].clone()).unwrap();
            self.send(lsp_server::Message::Response(lsp_server::Response::new_ok(
                id,
                serde_json::Value::Null,
            )));
        }

        /// Open the document at `path` with the text [`SLOPPY`].
        fn open(&self, path: &Path) {
            self.notify(
                "textDocument/didOpen",
                serde_json::json!({"textDocument": {"uri": file_uri(path),
                    "languageId": "markdown", "version": 1, "text": SLOPPY}}),
            );
        }

        /// Every message from the server up to and including the first that `stop` takes.
        fn until(&self, stop: &dyn Fn(&serde_json::Value) -> bool) -> Vec<serde_json::Value> {
            let mut frames = Vec::new();
            loop {
                let message = self.client.receiver.recv_timeout(WAIT).unwrap();
                let frame = serde_json::to_value(&message).unwrap();
                let done = stop(&frame);
                frames.push(frame);
                if done {
                    return frames;
                }
            }
        }

        /// Shut the server down and wait for it to end.
        fn finish(self) {
            self.send(lsp_server::Message::Request(lsp_server::Request::new(
                lsp_server::RequestId::from(2),
                "shutdown".to_owned(),
                serde_json::Value::Null,
            )));
            self.until(&|m| m["id"] == 2);
            self.notify("exit", serde_json::Value::Null);
            self.serving.join().unwrap().unwrap();
        }
    }

    /// The diagnostic codes of each publication for the document at `uri` in `frames`.
    fn codes_on(frames: &[serde_json::Value], uri: &str) -> Vec<Vec<String>> {
        frames
            .iter()
            .filter(|m| published_on(m, uri))
            .map(diagnostic_codes)
            .collect()
    }

    /// Whether `message` publishes the diagnostics of the document at `uri`.
    fn published_on(message: &serde_json::Value, uri: &str) -> bool {
        message["method"] == "textDocument/publishDiagnostics" && message["params"]["uri"] == uri
    }

    /// The codes of the diagnostics that `message` publishes.
    fn diagnostic_codes(message: &serde_json::Value) -> Vec<String> {
        message["params"]["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["code"].as_str().unwrap_or_default().to_owned())
            .collect()
    }
    /// plugin lock that the catalogue of the root config read, created before that build
    /// joined the cache, is named, though no cached build read it.
    #[test]
    fn the_check_of_the_watched_files_names_a_file_of_a_build_in_progress() {
        let (_dir, root, server) = nested_project();
        let linter = server.linter;
        let project = Arc::clone(&linter.project);
        let lock = root.join(slopvac_plugins::update::LOCK_PATH);
        let (reached, proceed) = pause_at(&project, Stage::CatalogBuilt);
        std::thread::scope(|scope| {
            let reload = scope.spawn(|| linter.reload(&[], &[]));
            // The reload has built the root catalogue and is about to cache it.
            reached.recv_timeout(WAIT).unwrap();
            std::fs::create_dir_all(lock.parent().unwrap()).unwrap();
            std::fs::write(&lock, "").unwrap();
            let changed = linter.reconcile(&[]);
            proceed.send(()).unwrap();
            reload.join().unwrap();
            assert_eq!(changed, std::slice::from_ref(&lock));
        });
    }

    /// A catalogue whose files changed after its build began is neither cached nor used by the
    /// lint that built it: a change of the nested config while the build of its catalogue
    /// runs, which no event reports, makes the lint read the config again and build anew, so
    /// the lint and the cache follow the file on disk.
    #[test]
    fn a_catalogue_whose_config_changed_while_it_was_built_is_neither_cached_nor_used() {
        let (_dir, root, server) = nested_project();
        let linter = server.linter;
        let project = Arc::clone(&linter.project);
        let document = root.join("sub/a.md");
        let (reached, proceed) = pause_at(&project, Stage::CatalogBuilt);
        std::thread::scope(|scope| {
            let lint = scope.spawn(|| lexicon_found(&linter, &document));
            // The lint built the catalogue of the nested config, which turns the lexicon off,
            // and is about to cache it.
            reached.recv_timeout(WAIT).unwrap();
            std::fs::write(root.join("sub/slopvac.toml"), "schema_version = 3\n").unwrap();
            *project.pause.lock().unwrap() = None;
            proceed.send(()).unwrap();
            assert!(lint.join().unwrap(), "the lint used the old catalogue");
        });
        let State::Ready(ready) = &project.loaded().state else {
            panic!("the project is ready");
        };
        let built = ready
            .catalogs
            .get(&config_key(&root, "sub"))
            .expect("the new catalogue");
        assert_eq!(lsp_stamp::changed(&built.inputs), Vec::<PathBuf>::new());
    }

    /// A lint whose rebuild is stale too, as its first build was, fails rather than use either
    /// catalogue, and caches neither: the next lint builds the catalogue of the file on disk.
    #[test]
    fn a_config_that_changes_during_both_builds_fails_the_lint_and_caches_nothing() {
        let (_dir, root, server) = nested_project();
        let linter = server.linter;
        let project = Arc::clone(&linter.project);
        let document = root.join("sub/a.md");
        let config = root.join("sub/slopvac.toml");
        let (reached, proceed) = pause_at(&project, Stage::CatalogBuilt);
        std::thread::scope(|scope| {
            let lint = scope.spawn(|| linter.lint(&document.display().to_string(), SLOPPY));
            reached.recv_timeout(WAIT).unwrap();
            std::fs::write(&config, "schema_version = 3\n").unwrap();
            proceed.send(()).unwrap();
            // The rebuild reads the config as it is now, and the file changes again.
            reached.recv_timeout(WAIT).unwrap();
            std::fs::write(&config, LEXICON_OFF).unwrap();
            *project.pause.lock().unwrap() = None;
            proceed.send(()).unwrap();
            let error = lint.join().unwrap().expect_err("the lint fails");
            assert_eq!(
                error.0,
                slopvac_messages::render(&crate::lint_messages::LspLintReason::InputsChanged)
            );
        });
        let (catalogs, ..) = cached_configs(&project);
        assert!(
            !catalogs.contains(&config_key(&root, "sub")),
            "{catalogs:?}"
        );
        assert!(!lexicon_found(&linter, &document));
    }

    /// While the client's watch covers none of its files, a cached catalogue is checked
    /// against the disk each time a lint uses it: a change of the nested config that no event
    /// reports drops it, and the lint reads the config again.
    #[test]
    fn a_cached_catalogue_whose_config_changed_unreported_is_not_used() {
        let (_dir, root, server) = nested_project();
        let document = root.join("sub/a.md");
        assert!(!lexicon_found(&server.linter, &document));
        std::fs::write(root.join("sub/slopvac.toml"), "schema_version = 3\n").unwrap();
        assert!(lexicon_found(&server.linter, &document));
    }

    /// An acknowledged watch covers the files it names, but not one that the check after the
    /// acknowledgement found changed: the reload for that file has not run yet, so a lint
    /// meanwhile still checks the catalogue that read it.
    #[test]
    fn a_file_that_the_check_after_an_acknowledgement_found_changed_stays_unconfirmed() {
        let (_dir, root, server) = nested_project();
        let linter = server.linter;
        let document = root.join("sub/a.md");
        assert!(!lexicon_found(&linter, &document));
        let config = root.join("sub/slopvac.toml");
        std::fs::write(&config, "schema_version = 3\n").unwrap();
        let changed = linter.reconcile(&linter.watched());
        assert!(changed.contains(&config), "{changed:?}");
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
            linter.reload(&[], &[]);
            proceed.send(()).unwrap();
            early.join().unwrap();
        });
        let State::Ready(ready) = &project.loaded().state else {
            panic!("the reload succeeded");
        };
        assert_eq!(ready.engines.len(), 0);
    }

    /// The files of the fixture: a terms file that declares `Zorblax`, and a document that
    /// writes `zorblax`, which `core:terms.casing` flags.
    const FIXTURE_CONFIG: &str = include_str!("../tests/fixtures/lsp_terms/slopvac.toml");
    const FIXTURE_TERMS: &str = include_str!("../tests/fixtures/lsp_terms/terms.toml");
    const SPELLED: &str = include_str!("../tests/fixtures/lsp_terms/doc.md");
    const CASING: &str = "core:terms.casing";
    const LOWERCASE_TERM: &str =
        "schema_version = 3\n\n[[terms]]\nterm = \"zorblax\"\nkind = \"product\"\n";

    /// A project whose terms file declares `terms`, and its server.
    fn terms_project(terms: &str) -> (tempfile::TempDir, PathBuf, ProjectServer) {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().canonicalize().expect("canonical");
        std::fs::write(root.join("slopvac.toml"), FIXTURE_CONFIG).expect("config");
        std::fs::write(root.join("terms.toml"), terms).expect("terms");
        let server = project_linter(&root);
        assert!(server.failures.is_empty(), "a project");
        (dir, root, server)
    }

    /// The casing findings of [`SPELLED`] as the editor reports them.
    fn flagged(linter: &ProjectLinter, root: &Path) -> Vec<String> {
        let path = root.join("doc.md").display().to_string();
        let linted = linter.lint(&path, SPELLED).expect("linted");
        linted
            .findings
            .iter()
            .filter(|f| f.rule_id().to_string() == CASING)
            .map(|f| f.matched_text().to_owned())
            .collect()
    }

    /// A buffer with no local path, such as an editor's unsaved `untitled:` buffer, takes the
    /// config of the folder the server runs in: its terms apply.
    #[test]
    fn a_buffer_with_no_local_path_takes_the_config_of_the_server_folder() {
        let (_dir, _root, server) = terms_project(FIXTURE_TERMS);
        let linted = server
            .linter
            .lint("untitled:Untitled-1", SPELLED)
            .expect("linted");
        let flagged: Vec<String> = linted
            .findings
            .iter()
            .filter(|f| f.rule_id().to_string() == CASING)
            .map(|f| f.matched_text().to_owned())
            .collect();
        assert_eq!(flagged, ["zorblax"]);
    }

    /// The engine cache key holds the entries the terms files add, so an engine built for the
    /// old terms file is not reused after the file changes under the same path.
    #[test]
    fn an_edited_terms_file_gets_its_own_engine() {
        let (_dir, root, server) = terms_project(FIXTURE_TERMS);
        assert_eq!(flagged(&server.linter, &root), ["zorblax"]);
        std::fs::write(root.join("terms.toml"), LOWERCASE_TERM).expect("terms");
        assert_eq!(flagged(&server.linter, &root), Vec::<String>::new());
        std::fs::write(root.join("terms.toml"), FIXTURE_TERMS).expect("terms");
        assert_eq!(flagged(&server.linter, &root), ["zorblax"]);
    }

    /// [`FIXTURE_TERMS`] with one terms pattern, `pattern`.
    fn terms_with_pattern(pattern: &str) -> String {
        format!("{FIXTURE_TERMS}\n[[patterns]]\npattern = '{pattern}'\n")
    }

    /// The findings of `core:docs-discipline.history-internal-reference`, a lexical rule, in
    /// `text` as the editor reports them.
    fn history_keys(linter: &ProjectLinter, root: &Path, text: &str) -> Vec<String> {
        let path = root.join("doc.md").display().to_string();
        let linted = linter.lint(&path, text).expect("linted");
        linted
            .findings
            .iter()
            .filter(|f| f.rule_id().as_str() == "core:docs-discipline.history-internal-reference")
            .map(|f| f.matched_text().to_owned())
            .collect()
    }

    /// A lint that reuses the cached engine compiles no terms pattern, even when the document
    /// text differs. A changed pattern source gets an engine of its own, compiled once, whose
    /// pattern exempts its match.
    #[test]
    fn an_engine_cache_hit_compiles_no_terms_pattern() {
        let (_dir, root, server) = terms_project(&terms_with_pattern(r"\bACME-\d+\b"));
        let compiles = slopvac_engine::term_pattern_compiles;
        let first = "# Notes\n\nThe cache key changed because of PLAT-1042.\n";
        let second = "# Notes\n\nThe cache key changed for PLAT-1042 today.\n";
        let before = compiles();
        assert_eq!(history_keys(&server.linter, &root, first), ["PLAT-1042"]);
        assert_eq!(
            compiles() - before,
            1,
            "the first lint compiles the pattern"
        );
        let before = compiles();
        assert_eq!(history_keys(&server.linter, &root, second), ["PLAT-1042"]);
        assert_eq!(compiles() - before, 0, "a cache hit compiles nothing");
        std::fs::write(root.join("terms.toml"), terms_with_pattern(r"\bPLAT-\d+\b"))
            .expect("terms");
        let before = compiles();
        assert_eq!(
            history_keys(&server.linter, &root, second),
            Vec::<String>::new()
        );
        assert_eq!(compiles() - before, 1, "a changed source compiles again");
    }

    /// The engine cache key holds the terms file and entry of each pattern, not only the sources
    /// in rank order: a pattern that moves to the next configured file leaves the sources as
    /// they were, and its failure names the file that holds it now.
    #[test]
    fn a_terms_pattern_moved_to_another_file_gets_its_own_engine() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().canonicalize().expect("canonical");
        let none = "schema_version = 3\nterms = []\n";
        let failing = format!(
            "{none}\n[[patterns]]\npattern = '(*NO_JIT)(*LIMIT_MATCH=1)\\bACME-(?:\\d|x)+\\b'\n"
        );
        std::fs::write(
            root.join("slopvac.toml"),
            "schema_version = 3\n\n[terms]\nfiles = [\"a.toml\", \"b.toml\"]\n",
        )
        .expect("config");
        std::fs::write(root.join("a.toml"), &failing).expect("terms");
        std::fs::write(root.join("b.toml"), none).expect("terms");
        let server = project_linter(&root);
        assert!(server.failures.is_empty(), "a project");
        let failure = || {
            let path = root.join("doc.md").display().to_string();
            let linted = server.linter.lint(&path, "ACME cites ACME-12.\n");
            linted.expect_err("the pattern is at its match limit").0
        };
        let first = failure();
        assert!(first.contains("terms pattern 1 of a.toml"), "{first}");
        std::fs::write(root.join("a.toml"), none).expect("terms");
        std::fs::write(root.join("b.toml"), &failing).expect("terms");
        let moved = failure();
        assert!(moved.contains("terms pattern 1 of b.toml"), "{moved}");
    }

    /// A slow terms pattern warns once for the config load, not once for each document: the
    /// first lint queues one `term-pattern-slow` warning that names the pattern and its terms
    /// file, and later lints of other text queue none.
    #[test]
    fn a_slow_terms_pattern_warns_once_per_config_load() {
        let (_dir, root, server) = terms_project(&terms_with_pattern(r"\b(?:ACME-\d+)+\b"));
        let slow = |notices: Vec<Notice>| {
            notices
                .into_iter()
                .filter(|n| n.code.as_str() == "term-pattern-slow")
                .map(|n| n.message.as_str().to_owned())
                .collect::<Vec<_>>()
        };
        let _ = server.linter.take_notices();
        history_keys(&server.linter, &root, "# Notes\n\nIt follows PLAT-1042.\n");
        let first = slow(server.linter.take_notices());
        assert_eq!(first.len(), 1, "{first:?}");
        assert!(
            first[0].contains("terms pattern 1 of terms.toml has a nested repeat"),
            "{first:?}"
        );
        history_keys(&server.linter, &root, "# Other\n\nIt cites PLAT-7.\n");
        assert_eq!(slow(server.linter.take_notices()), Vec::<String>::new());
    }

    /// A failure as a test compares it: the code, the file, and the line and UTF-16 column.
    type Shown<'a> = (&'a str, &'a Path, Option<(usize, usize)>);

    /// A root with a config in each of `dirs`, and its server.
    fn configs_project(dirs: &[&str]) -> (tempfile::TempDir, PathBuf, ProjectServer) {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().canonicalize().expect("canonical");
        for sub in dirs {
            std::fs::create_dir_all(root.join(sub)).expect("mkdir");
            std::fs::write(root.join(sub).join("slopvac.toml"), "schema_version = 3\n")
                .expect("config");
        }
        let server = project_linter(&root);
        assert!(server.failures.is_empty(), "a project");
        (dir, root, server)
    }

    /// The configs of the cached catalogues, and of the cached engines and probes, as sets.
    fn cached_configs(
        project: &Project,
    ) -> (
        BTreeSet<ConfigKey>,
        BTreeSet<ConfigKey>,
        BTreeSet<ConfigKey>,
    ) {
        let State::Ready(ready) = &project.loaded().state else {
            panic!("the project is ready");
        };
        (
            ready.catalogs.iter().map(|(key, _)| key.clone()).collect(),
            ready
                .engines
                .iter()
                .map(|((key, ..), _)| key.clone())
                .collect(),
            ready
                .probes
                .iter()
                .map(|((key, ..), _)| key.clone())
                .collect(),
        )
    }

    fn config_key(root: &Path, dir: &str) -> ConfigKey {
        ConfigKey::File(root.join(dir).join("slopvac.toml"))
    }

    /// Build the catalogue of the config of `dir` under `root`, as the lint of a document there
    /// does first, without building an engine.
    fn touch_catalogue(project: &Project, root: &Path, dir: &str) {
        let epoch = project.epoch().expect("a loaded project");
        let config = project.config_in(&root.join(dir), epoch).expect("a config");
        project
            .catalog(epoch, config.as_ref())
            .expect("a catalogue");
    }

    /// Documents under more configs than the bound leave eight catalogues. A new
    /// config evicts the catalogue whose last use is the oldest, with its engines and probes:
    /// a catalogue used again survives configs that came after it.
    #[test]
    fn the_catalogue_cache_never_grows_past_its_bound() {
        // The bound the contract states (config.md, section 1.3.5), not the constant.
        const BOUND: usize = 8;
        let dirs: Vec<String> = (0..BOUND + 2).map(|n| format!("d{n}")).collect();
        let names: Vec<&str> = dirs.iter().map(String::as_str).collect();
        let (_dir, root, server) = configs_project(&names);
        let project = &server.linter.project;
        // `d0` and `d1` get an engine and a probe, the next six only their catalogues, which
        // fills the cache.
        for name in &names[..2] {
            lexicon_found(&server.linter, &root.join(name).join("a.md"));
        }
        for name in &names[2..BOUND] {
            touch_catalogue(project, &root, name);
        }
        assert_eq!(cached_configs(project).0.len(), BOUND);
        // `d0` is used again, so `d1` and then `d2` are the oldest when the last two arrive.
        touch_catalogue(project, &root, names[0]);
        for name in &names[BOUND..] {
            touch_catalogue(project, &root, name);
        }
        let (catalogs, engines, probes) = cached_configs(project);
        assert_eq!(catalogs.len(), BOUND);
        let d0 = config_key(&root, "d0");
        assert!(catalogs.contains(&d0), "{catalogs:?}");
        assert!(engines.contains(&d0) && probes.contains(&d0), "{engines:?}");
        for evicted in ["d1", "d2"] {
            assert!(
                !catalogs.contains(&config_key(&root, evicted)),
                "{catalogs:?}"
            );
        }
        assert!(engines.is_subset(&catalogs), "{engines:?}");
        assert!(probes.is_subset(&catalogs), "{probes:?}");
    }

    const HISTORY: &str = "core:docs-discipline.history-internal-reference";
    const HISTORY_TEXT: &str = "The retry loop landed in commit 3f9a2c1 after the outage.\n";

    /// A config whose `[[genres]]` block gives every file `genre`.
    fn genre_config(genre: &str) -> String {
        format!("schema_version = 3\n\n[[genres]]\nfiles = [\"**\"]\ngenre = \"{genre}\"\n")
    }

    /// A probe built while its catalogue was dropped does not outlive it: the next catalogue
    /// of the config, after an edit of its genres that leaves the lock as it was, chooses the
    /// genre from the edited config. The assigned `change-comms` turns the history rule off,
    /// and the genre the buffer's signals choose keeps it on.
    #[test]
    fn a_probe_built_from_a_dropped_catalogue_is_not_reused_by_the_next_one() {
        let others: Vec<String> = (0..8).map(|n| format!("d{n}")).collect();
        let mut dirs: Vec<&str> = others.iter().map(String::as_str).collect();
        dirs.push("a");
        let (_dir, root, server) = configs_project(&dirs);
        let config = root.join("a/slopvac.toml");
        std::fs::write(&config, genre_config("change-comms")).expect("config");
        let linter = &server.linter;
        let project = Arc::clone(&linter.project);
        let document = root.join("a/doc.md").display().to_string();
        let history = |linted: Linted| {
            linted
                .findings
                .iter()
                .any(|f| f.rule_id().to_string() == HISTORY)
        };
        let (reached, proceed) = pause_at(&project, Stage::ProbeBuilt);
        std::thread::scope(|scope| {
            let early = scope.spawn(|| linter.lint(&document, HISTORY_TEXT).expect("linted"));
            reached.recv_timeout(WAIT).unwrap();
            // Eight other configs drop the catalogue of `a` while its probe is being built.
            for other in &others {
                touch_catalogue(&project, &root, other);
            }
            assert!(
                !cached_configs(&project).0.contains(&config_key(&root, "a")),
                "the catalogue of `a` is dropped"
            );
            proceed.send(()).unwrap();
            assert!(!history(early.join().unwrap()), "`change-comms` holds");
        });
        // Neither the probe nor the engine that lint built from the dropped catalogue stays.
        let a = config_key(&root, "a");
        let (_, engines, probes) = cached_configs(&project);
        assert!(!engines.contains(&a), "{engines:?}");
        assert!(!probes.contains(&a), "{probes:?}");
        *project.pause.lock().unwrap() = None;
        // The edit takes the assignment out, so the genre comes from the buffer's signals.
        std::fs::write(&config, "schema_version = 3\n").expect("config");
        linter.reload(
            std::slice::from_ref(&config),
            std::slice::from_ref(&document),
        );
        let linted = linter.lint(&document, HISTORY_TEXT).expect("linted");
        assert!(history(linted), "the edited genre applies");
        let (catalogs, engines, probes) = cached_configs(&project);
        assert!(engines.is_subset(&catalogs), "{engines:?}");
        assert!(probes.is_subset(&catalogs), "{probes:?}");
    }

    /// A change drops the catalogue of each config that read the changed file, with its engines
    /// and probes, and keeps the others: a config file drops its own, the plugin lock under a
    /// root drops that root's, and a file that two configs extend drops both.
    #[test]
    fn a_change_drops_only_the_catalogues_built_from_the_changed_file() {
        let (_dir, root, server) = configs_project(&["a", "b", "c"]);
        std::fs::write(root.join("base.toml"), "schema_version = 3\n").expect("base");
        for sub in ["b", "c"] {
            std::fs::write(
                root.join(sub).join("slopvac.toml"),
                "schema_version = 3\nextends = [\"../base.toml\"]\n",
            )
            .expect("config");
        }
        let linter = &server.linter;
        let lint_all = || {
            for sub in ["a", "b", "c"] {
                touch_catalogue(&linter.project, &root, sub);
            }
        };
        let keys = |subs: &[&str]| -> BTreeSet<ConfigKey> {
            subs.iter().map(|sub| config_key(&root, sub)).collect()
        };
        // The engine and the probe of `a` go with its catalogue.
        lexicon_found(linter, &root.join("a/x.md"));
        let changes: [(PathBuf, &[&str]); 3] = [
            (root.join("a/slopvac.toml"), &["b", "c"]),
            (
                root.join("b").join(slopvac_plugins::update::LOCK_PATH),
                &["a", "c"],
            ),
            (root.join("base.toml"), &["a"]),
        ];
        for (file, kept) in changes {
            lint_all();
            linter.reload(std::slice::from_ref(&file), &[]);
            let (catalogs, engines, probes) = cached_configs(&linter.project);
            assert_eq!(catalogs, keys(kept), "after a change of {}", file.display());
            assert!(engines.is_subset(&catalogs), "{engines:?}");
            assert!(probes.is_subset(&catalogs), "{probes:?}");
        }
    }

    /// A change of the trust record drops every catalogue whose config lists a plugin, and
    /// keeps the ones that list none.
    #[test]
    fn a_trust_record_change_drops_the_catalogues_that_list_plugins() {
        let (_dir, root, server) = configs_project(&["a"]);
        let project = &server.linter.project;
        touch_catalogue(project, &root, "a");
        let trust = root.join("state/trust.json");
        let listed = config_key(&root, "listed");
        {
            let mut loaded = project.loaded();
            let State::Ready(ready) = &mut loaded.state else {
                panic!("the project is ready");
            };
            let mut built = Built::core(&ready.core);
            built.plugins = true;
            ready.catalogs.insert(listed.clone(), Arc::new(built));
        }
        let ready_reset = |changed: &Path| {
            let mut loaded = project.loaded();
            let State::Ready(ready) = &mut loaded.state else {
                panic!("the project is ready");
            };
            ready.reset(&[changed.to_path_buf()], &names_of(&trust));
        };
        ready_reset(&root.join("unrelated.toml"));
        let (catalogs, ..) = cached_configs(project);
        assert!(catalogs.contains(&listed), "{catalogs:?}");
        ready_reset(&trust);
        let (catalogs, ..) = cached_configs(project);
        assert_eq!(catalogs, BTreeSet::from([config_key(&root, "a")]));
    }

    /// Under cache pressure, a hot engine that is touched between cold misses is built once.
    #[test]
    fn nightly_a_hot_engine_is_not_rebuilt_after_cold_misses() {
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

    const HOOKS_CONFIG: &str = "schema_version = 3\n\n[hooks]\ntaggers = [\"acme:sentinel\"]\n";

    /// The hooks notices among `notices`.
    fn hooks_notices(notices: &[Notice]) -> usize {
        let code = hooks_notice_code().expect("the hooks notice");
        notices
            .iter()
            .filter(|n| n.code.to_string() == code)
            .count()
    }

    /// A hooks notice that a lint queued and the server has not taken yet shows once, whether
    /// the reload that runs first drops the catalogue that gave it or keeps it: the notice is
    /// neither lost with the queue nor shown again by the catalogue built anew.
    #[rstest::rstest]
    #[case::its_config_saved("sub/slopvac.toml")]
    #[case::another_file_saved("other.toml")]
    fn a_hooks_notice_queued_before_a_reload_shows_once(#[case] saved: &str) {
        let (_dir, root, server) = configs_project(&["sub"]);
        std::fs::write(root.join("sub/slopvac.toml"), HOOKS_CONFIG).expect("hooks");
        let linter = &server.linter;
        let document = root.join("sub/a.md");
        assert!(lexicon_found(linter, &document), "a linted document");
        // The worker would take the notice now; the reload runs first.
        let reloaded = linter.reload(&[root.join(saved)], &[document.display().to_string()]);
        let taken = linter.take_notices();
        assert_eq!(
            (hooks_notices(&reloaded.notices), hooks_notices(&taken)),
            (1, 0),
            "{:?} {taken:?}",
            reloaded.notices
        );
        // Delivered, it never shows again in the session.
        let again = linter.reload(
            &[root.join("sub/slopvac.toml")],
            &[document.display().to_string()],
        );
        assert_eq!(hooks_notices(&again.notices), 0, "{:?}", again.notices);
        assert_eq!(hooks_notices(&linter.take_notices()), 0);
    }

    /// The core presets, with a count of the config files the loader parsed that list `styles`:
    /// the loader checks the list of each such file once for each parse.
    #[derive(Default)]
    struct CountingPresets {
        parsed: std::sync::atomic::AtomicUsize,
    }

    impl CountingPresets {
        fn parsed(&self) -> usize {
            self.parsed.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    impl Presets for CountingPresets {
        fn style(&self, name: &str) -> Option<Vec<slopvac_config::Setting>> {
            lint_settings::presets().style(name)
        }

        fn style_layers(&self, listed: &[String]) -> Vec<Vec<slopvac_config::Setting>> {
            lint_settings::presets().style_layers(listed)
        }

        fn check_styles(&self, listed: &[String]) -> Result<(), slopvac_config::PresetFailure> {
            self.parsed
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            lint_settings::presets().check_styles(listed)
        }

        fn genre_settings(&self, listed: &[String]) -> bool {
            lint_settings::presets().genre_settings(listed)
        }

        fn genre_chain(&self, name: &str) -> Vec<Vec<slopvac_config::Setting>> {
            lint_settings::presets().genre_chain(name)
        }

        fn plugin_config(&self, name: &str) -> Option<slopvac_config::PluginFile> {
            lint_settings::presets().plugin_config(name)
        }
    }

    /// A reload reads a config that several open folders share once after the stamps of its
    /// files, not once for each folder: the config of the folder the server runs in, which
    /// extends a base that lists `styles`, serves three open folders below it, and the base is
    /// parsed twice, by the reload's first read and by the stamped read that the folders share.
    #[test]
    fn folders_that_share_an_extends_chain_parse_it_once_after_its_stamps() {
        let (_dir, root, server) = configs_project(&[]);
        std::fs::write(
            root.join("slopvac.toml"),
            "schema_version = 3\nextends = [\"base.toml\"]\n",
        )
        .expect("config");
        std::fs::write(root.join("base.toml"), "schema_version = 3\nstyles = []\n").expect("base");
        let open: Vec<String> = ["a", "b", "c"]
            .iter()
            .map(|sub| {
                std::fs::create_dir_all(root.join(sub)).expect("mkdir");
                root.join(sub).join("doc.md").display().to_string()
            })
            .collect();
        let presets = Arc::new(CountingPresets::default());
        let counted: Arc<dyn Presets + Send + Sync> = Arc::<CountingPresets>::clone(&presets);
        assert!(server.linter.project.presets.set(counted).is_ok());

        let reloaded = server.linter.reload(&[], &open);

        assert!(reloaded.failures.is_empty(), "{:?}", reloaded.failures);
        assert_eq!(presets.parsed(), 2);
        for doc in &open {
            assert!(lexicon_found(&server.linter, Path::new(doc)), "{doc}");
        }
        assert_eq!(
            presets.parsed(),
            2,
            "the lints use the configs of the reload"
        );
    }

    /// A config whose validation fails at a key, shared by the folder the server runs in and
    /// two open folders below it, gives a reload one failure with its position: the text of a
    /// config of near the size cap is kept once, not once for each folder.
    #[test]
    fn a_failure_of_a_config_that_several_folders_share_is_kept_once() {
        let (_dir, root, server) = configs_project(&[]);
        let head = "schema_version = 3\nstyles = [\"no-such-style\"]\n# ";
        let cap = usize::try_from(slopvac_config::MAX_CONFIG_BYTES).expect("a size");
        let padding = "x".repeat(cap - head.len() - 64);
        let config = root.join("slopvac.toml");
        std::fs::write(&config, format!("{head}{padding}\n")).expect("config");
        let open: Vec<String> = ["a", "b"]
            .iter()
            .map(|sub| {
                std::fs::create_dir_all(root.join(sub)).expect("mkdir");
                root.join(sub).join("doc.md").display().to_string()
            })
            .collect();
        let reloaded = server.linter.reload(std::slice::from_ref(&config), &open);
        let shown: Vec<Shown<'_>> = reloaded
            .failures
            .iter()
            .map(|f| {
                (
                    f.code.as_str(),
                    f.path.as_path(),
                    f.position
                        .map(|p| p.lsp(slopvac_model::PositionEncoding::Utf16)),
                )
            })
            .collect();
        assert_eq!(shown, [("unknown-style", config.as_path(), Some((1, 0)))]);
    }

    /// The failure queue keeps one failure for each file: nine configs that extend one config
    /// near the size cap, whose validation fails at a key, queue its text once, though the
    /// catalogue cache holds eight of them, and one drain shows it at its position.
    #[test]
    fn heavy_configs_that_extend_one_failing_file_queue_its_failure_once() {
        let subs: Vec<String> = (0..=MAX_CATALOGS).map(|n| format!("c{n}")).collect();
        let subs: Vec<&str> = subs.iter().map(String::as_str).collect();
        let (_dir, root, server) = configs_project(&subs);
        let head = "schema_version = 3\nstyles = [\"no-such-style\"]\n# ";
        let cap = usize::try_from(slopvac_config::MAX_CONFIG_BYTES).expect("a size");
        let base = root.join("base.toml");
        let padding = "x".repeat(cap - head.len() - 64);
        std::fs::write(&base, format!("{head}{padding}\n")).expect("base");
        for sub in &subs {
            std::fs::write(
                root.join(sub).join("slopvac.toml"),
                "schema_version = 3\nextends = [\"../base.toml\"]\n",
            )
            .expect("config");
        }
        let project = &server.linter.project;
        for sub in &subs {
            touch_catalogue(project, &root, sub);
        }
        let queued = {
            let State::Ready(ready) = &project.loaded().state else {
                panic!("the project is ready");
            };
            ready.failures.len()
        };
        let drained = server.linter.take_failures();
        let shown: Vec<Shown<'_>> = drained
            .failures
            .iter()
            .map(|f| {
                (
                    f.code.as_str(),
                    f.path.as_path(),
                    f.position
                        .map(|p| p.lsp(slopvac_model::PositionEncoding::Utf16)),
                )
            })
            .collect();
        assert_eq!(
            (queued, shown),
            (1, vec![("unknown-style", base.as_path(), Some((1, 0)))])
        );
    }

    /// A hooks notice that a lint queued goes with its catalogue when a ninth config evicts
    /// it: once the hooks are gone, the reload shows no notice, and while they stay, the
    /// catalogue built again shows one.
    #[rstest::rstest]
    #[case::hooks_removed("schema_version = 3\n", 0)]
    #[case::hooks_kept(HOOKS_CONFIG, 1)]
    fn a_queued_hooks_notice_goes_with_its_evicted_catalogue(
        #[case] edited: &str,
        #[case] expected: usize,
    ) {
        let others: Vec<String> = (0..MAX_CATALOGS).map(|n| format!("o{n}")).collect();
        let mut subs: Vec<&str> = others.iter().map(String::as_str).collect();
        subs.push("sub");
        let (_dir, root, server) = configs_project(&subs);
        let config = root.join("sub/slopvac.toml");
        std::fs::write(&config, HOOKS_CONFIG).expect("hooks");
        let linter = &server.linter;
        let document = root.join("sub/a.md");
        assert!(lexicon_found(linter, &document), "a linted document");
        for other in &others {
            touch_catalogue(&linter.project, &root, other);
        }
        assert!(
            !cached_configs(&linter.project)
                .0
                .contains(&config_key(&root, "sub")),
            "the catalogue of `sub` is evicted"
        );
        std::fs::write(&config, edited).expect("edit");
        let reloaded = linter.reload(
            std::slice::from_ref(&config),
            &[document.display().to_string()],
        );
        let taken = linter.take_notices();
        assert_eq!(
            (hooks_notices(&reloaded.notices), hooks_notices(&taken)),
            (expected, 0),
            "{:?} {taken:?}",
            reloaded.notices
        );
    }

    /// Nine open configs that name hooks, one more than the catalogue cache holds, each show
    /// the hooks notice once, whether a reload or a batch of lints builds them: the cache
    /// turnover of one load does not erase a notice that a finished build gave. A second
    /// reload shows none again.
    #[rstest::rstest]
    #[case::by_reload(false)]
    #[case::by_lints(true)]
    fn heavy_nine_configs_that_name_hooks_each_show_the_notice_once(#[case] lint_first: bool) {
        let subs: Vec<String> = (0..=MAX_CATALOGS).map(|n| format!("h{n}")).collect();
        let subs: Vec<&str> = subs.iter().map(String::as_str).collect();
        let (_dir, root, server) = configs_project(&subs);
        let linter = &server.linter;
        let open: Vec<String> = subs
            .iter()
            .map(|sub| {
                std::fs::write(root.join(sub).join("slopvac.toml"), HOOKS_CONFIG).expect("hooks");
                root.join(sub).join("a.md").display().to_string()
            })
            .collect();
        let other = root.join("other.toml");
        let mut shown = 0;
        if lint_first {
            for document in &open {
                assert!(lexicon_found(linter, Path::new(document)), "{document}");
            }
        } else {
            shown += hooks_notices(&linter.reload(std::slice::from_ref(&other), &open).notices);
        }
        shown += hooks_notices(&linter.take_notices());
        assert_eq!(shown, subs.len(), "one notice for each config");
        let again = linter.reload(std::slice::from_ref(&other), &open);
        assert_eq!(
            (
                hooks_notices(&again.notices),
                hooks_notices(&linter.take_notices())
            ),
            (0, 0),
            "{:?}",
            again.notices
        );
    }

    /// A trust record that links to a file keeps the name of that file while the file is gone,
    /// so recreating it is a change of the record.
    #[cfg(unix)]
    #[test]
    fn a_linked_trust_record_keeps_the_name_of_its_deleted_target() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().canonicalize().expect("canonical");
        std::fs::create_dir_all(root.join("state")).expect("mkdir");
        let target = root.join("elsewhere.json");
        std::fs::write(&target, "{}").expect("target");
        let record = root.join("state/trust.json");
        std::os::unix::fs::symlink("../elsewhere.json", &record).expect("link");
        assert!(names_of(&record).contains(&target));
        std::fs::remove_file(&target).expect("delete");
        let names = names_of(&record);
        assert!(names.contains(&target), "{names:?}");
        assert!(names.contains(&record), "{names:?}");
    }

    /// A relative link in a linked state directory points from the directory the link is in on
    /// disk: `state -> real/state` with `trust.json -> ../pins.json` names `real/pins.json`,
    /// also once that file is gone.
    #[cfg(unix)]
    #[test]
    fn a_relative_trust_link_in_a_linked_state_directory_names_its_real_target() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().canonicalize().expect("canonical");
        std::fs::create_dir_all(root.join("real/state")).expect("mkdir");
        std::os::unix::fs::symlink(root.join("real/state"), root.join("state")).expect("link");
        let target = root.join("real/pins.json");
        std::fs::write(&target, "{}").expect("target");
        let record = root.join("state/trust.json");
        std::os::unix::fs::symlink("../pins.json", &record).expect("link");
        std::fs::remove_file(&target).expect("delete");
        let names = names_of(&record);
        assert!(names.contains(&target), "{names:?}");
        assert!(!names.contains(&root.join("pins.json")), "{names:?}");
    }

    /// A link in the target of the trust link is followed before the `..` after it applies,
    /// as the kernel resolves it: `trust.json -> dirlink/../pins.json` with
    /// `dirlink -> elsewhere/sub` names `elsewhere/pins.json`, also once that file is gone.
    #[cfg(unix)]
    #[test]
    fn a_link_inside_the_trust_link_target_is_followed_before_its_dot_dot() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().canonicalize().expect("canonical");
        std::fs::create_dir_all(root.join("state")).expect("mkdir");
        std::fs::create_dir_all(root.join("elsewhere/sub")).expect("mkdir");
        std::os::unix::fs::symlink(root.join("elsewhere/sub"), root.join("state/dirlink"))
            .expect("link");
        let target = root.join("elsewhere/pins.json");
        std::fs::write(&target, "{}").expect("target");
        let record = root.join("state/trust.json");
        std::os::unix::fs::symlink("dirlink/../pins.json", &record).expect("link");
        assert!(record.is_file(), "the link resolves");
        std::fs::remove_file(&target).expect("delete");
        let names = names_of(&record);
        assert!(names.contains(&target), "{names:?}");
        assert!(!names.contains(&root.join("state/pins.json")), "{names:?}");
    }
}
