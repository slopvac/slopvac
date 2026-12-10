//! The `[formats]` table of a run: which hook reads a binary format that two or more enabled
//! hooks claim (config.md, section 1.3.3; plugin-protocol.md, section 5.5.1, check H43).
//!
//! The run resolves each format once, from the manifests the load read, so no plugin starts
//! to decide a route. A format the config maps goes to the mapped hook only. A format two or
//! more hooks claim without a mapping goes to no extractor, and its files get
//! `binary-format-ambiguous`. A format mapped to a plugin hook reaches that hook through
//! [`PluginHost`], which starts the trusted plugin when the run lints the first file of a
//! mapped format and shuts it down when the run ends.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use slopvac_config::LoadedConfig;
use slopvac_engine::{BinaryExtractor, Engine, EngineError, HookFailure};
use slopvac_extract::{BinaryFormat, Deadline, Extractor, Failure, Family, Reply};
use slopvac_plugin_loader::{BINARY_EXTRACTOR_KIND, Packs};
use slopvac_plugins::{HostConfig, Plugin, StderrLog};

use super::messages::{ClaimantLabel, RuleCatalogError};
use crate::errors::CliError;

/// The plugin id that names a built-in extractor in a mapping. It is reserved for the
/// built-in plugin, so no synced plugin takes it.
const BUILT_IN: &str = slopvac_model::RESERVED_ID;

/// Who claims a binary format: a built-in extractor or a plugin hook, distinct until
/// [`Claimant::label`].
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Claimant {
    /// The built-in extractor, by its hook id.
    BuiltIn(&'static str),
    /// A `binary-extractor` hook of a plugin.
    Plugin { name: String, hook: String },
}

impl Claimant {
    /// The text that names this claimant in a notice or an error: `plugin <name>:<hook>` or
    /// `core:<hook>`.
    fn label(&self) -> String {
        match self {
            Self::BuiltIn(hook) => slopvac_messages::render(&ClaimantLabel::BuiltIn {
                hook: (*hook).to_owned(),
            }),
            Self::Plugin { name, hook } => slopvac_messages::render(&ClaimantLabel::Plugin {
                name: name.clone(),
                hook: hook.clone(),
            }),
        }
    }

    /// Whether a mapping to `plugin:hook` names this claimant.
    fn is(&self, plugin: &str, hook: &str) -> bool {
        match self {
            Self::BuiltIn(id) => plugin == BUILT_IN && *id == hook,
            Self::Plugin { name, hook: id } => name == plugin && id == hook,
        }
    }
}

/// The hook id of the built-in extractor for `format`: `diagrams` for the PNG formats and
/// `office` for the Office Open XML and `OpenDocument` ones.
fn built_in_hook(format: BinaryFormat) -> &'static str {
    match format.family() {
        Family::Png => "diagrams",
        _ => "office",
    }
}

/// One key of `[formats]`: the format, the hook it names, and where the config sets it.
#[derive(Clone, Debug)]
struct Mapped {
    format: BinaryFormat,
    plugin: String,
    hook: String,
    place: String,
}

/// The `[formats]` table of a run's root config, with the config itself when a mapping can
/// need a plugin start.
#[derive(Clone, Debug, Default)]
pub(crate) struct FormatMap {
    entries: Vec<Mapped>,
    config: Option<Arc<LoadedConfig>>,
    /// The run's `--offline` flag.
    offline: bool,
}

impl FormatMap {
    /// The mappings of `config`. The config validator already refused an unknown format id
    /// and a value that is not `<plugin>:<hook>`, so each key here is a known format.
    pub(crate) fn of(config: Option<&LoadedConfig>) -> Self {
        let Some(config) = config else {
            return Self::default();
        };
        let entries: Vec<Mapped> = BinaryFormat::ALL
            .iter()
            .filter_map(|&format| {
                let setting = config.project_setting(&["formats", format.as_str()])?;
                let (plugin, hook) = setting.value.as_str()?.split_once(':')?;
                let source = &setting.source;
                // A config file name can hold control characters, and the place reaches stderr.
                let place = match (source.file.as_deref(), source.line, source.column) {
                    (Some(file), Some(line), Some(column)) => format!("{file}:{line}:{column}"),
                    (Some(file), _, _) => file.to_owned(),
                    _ => String::new(),
                };
                let place = slopvac_sanitize::line(&place);
                Some(Mapped {
                    format,
                    plugin: plugin.to_owned(),
                    hook: hook.to_owned(),
                    place,
                })
            })
            .collect();
        let config = (!entries.is_empty()).then(|| Arc::new(config.clone()));
        Self {
            entries,
            config,
            offline: false,
        }
    }

    /// This table for a run whose `--offline` flag is `offline`.
    pub(crate) const fn offline(mut self, offline: bool) -> Self {
        self.offline = offline;
        self
    }

    fn get(&self, format: BinaryFormat) -> Option<&Mapped> {
        self.entries.iter().find(|m| m.format == format)
    }
}

/// The routes of a run's binary formats: the formats that go to no extractor, each with the
/// labels of its claimants, and the formats that go to a plugin hook.
#[derive(Default)]
pub(crate) struct Routing {
    ambiguous: Vec<(BinaryFormat, Vec<String>)>,
    plugins: Vec<(BinaryFormat, Arc<PluginHost>, String)>,
}

impl std::fmt::Debug for Routing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Routing")
            .field("ambiguous", &self.ambiguous)
            .field("plugins", &self.plugins.len())
            .finish()
    }
}

/// Each format that a built-in extractor reads or a `binary-extractor` hook of `packs` lists,
/// with every claimant, sorted.
fn claims(packs: Option<&Packs>) -> BTreeMap<&'static str, (BinaryFormat, BTreeSet<Claimant>)> {
    let mut claims: BTreeMap<&'static str, (BinaryFormat, BTreeSet<Claimant>)> = BTreeMap::new();
    let mut claim = |format: BinaryFormat, claimant: Claimant| {
        claims
            .entry(format.as_str())
            .or_insert_with(|| (format, BTreeSet::new()))
            .1
            .insert(claimant);
    };
    for &format in BinaryFormat::ALL {
        if slopvac_engine::builtin_binary_extractor(format).is_some() {
            claim(format, Claimant::BuiltIn(built_in_hook(format)));
        }
    }
    for pack in packs.iter().flat_map(|p| p.packs()) {
        let manifest = pack.manifest();
        let hooks = manifest.plugin.iter().flat_map(|p| &p.hooks);
        for hook in hooks.filter(|h| h.kind == BINARY_EXTRACTOR_KIND) {
            let claimant = Claimant::Plugin {
                name: slopvac_sanitize::line(&manifest.id.to_string()),
                hook: slopvac_sanitize::line(&hook.id),
            };
            for format in hook.formats.iter().filter_map(|f| BinaryFormat::from_id(f)) {
                claim(format, claimant.clone());
            }
        }
    }
    claims
}

impl Routing {
    /// The routes of a run over `packs` (none when the run loads no plugin) with the mappings
    /// of `map`. A mapping goes to the hook it names. Two or more claimants without a mapping
    /// make the format ambiguous. A format with one claimant and no mapping keeps its route.
    ///
    /// # Errors
    /// `config-format-unclaimed` for a mapping that names no hook that lists the format, a
    /// built-in one included.
    pub(crate) fn new(packs: Option<&Packs>, map: &FormatMap) -> Result<Self, CliError> {
        let claims = claims(packs);
        let mut routing = Self::default();
        let mut hosts: BTreeMap<String, Arc<PluginHost>> = BTreeMap::new();
        for mapped in &map.entries {
            let claimants = claims
                .get(mapped.format.as_str())
                .map(|(_, c)| c.iter().collect::<Vec<_>>())
                .unwrap_or_default();
            let Some(target) = claimants
                .iter()
                .find(|c| c.is(&mapped.plugin, &mapped.hook))
            else {
                return Err(unclaimed(mapped, &claimants));
            };
            if matches!(target, Claimant::Plugin { .. }) {
                let host = hosts.entry(mapped.plugin.clone()).or_insert_with(|| {
                    Arc::new(PluginHost::new(
                        mapped.plugin.clone(),
                        map.config.clone(),
                        map.offline,
                    ))
                });
                routing
                    .plugins
                    .push((mapped.format, Arc::clone(host), mapped.hook.clone()));
            }
        }
        for (format, claimants) in claims.into_values() {
            if claimants.len() > 1 && map.get(format).is_none() {
                let labels = claimants.iter().map(Claimant::label).collect();
                routing.ambiguous.push((format, labels));
            }
        }
        Ok(routing)
    }

    /// `engine` with these routes: each ambiguous format goes to no extractor, and each format
    /// mapped to a plugin hook goes to that hook.
    ///
    /// # Errors
    /// As [`Engine::with_resolved_binary_extractor`]; the routes list only hooks that list
    /// their format, so it refuses none of them.
    pub(crate) fn apply(&self, engine: Engine) -> Result<Engine, EngineError> {
        let engine = self
            .ambiguous
            .iter()
            .fold(engine, |engine, (format, labels)| {
                engine.with_ambiguous_binary_format(*format, labels.clone())
            });
        self.plugins
            .iter()
            .try_fold(engine, |engine, (format, host, hook)| {
                engine.with_resolved_binary_extractor(
                    *format,
                    Box::new(PluginHook {
                        host: Arc::clone(host),
                        hook: hook.clone(),
                        formats: [*format],
                    }),
                )
            })
    }
}

/// The error of a mapping that names no claimant of its format.
fn unclaimed(mapped: &Mapped, claimants: &[&Claimant]) -> CliError {
    let labels: Vec<String> = claimants
        .iter()
        .map(|c| format!("`{}`", c.label()))
        .collect();
    CliError::from(RuleCatalogError::FormatUnclaimed {
        place: mapped.place.clone(),
        format: mapped.format.as_str().to_owned(),
        hook: slopvac_sanitize::line(&format!("{}:{}", mapped.plugin, mapped.hook)),
        claimants: labels.join(", "),
    })
}

/// What a [`PluginHost`] holds: nothing before the first mapped file, the started plugin, or
/// the code of the failed start, which every later file of the plugin gets too.
enum State {
    Idle,
    Started(Box<Plugin>),
    Failed(&'static str),
}

/// A code plugin that one or more `[formats]` mappings name. It starts when the run lints the
/// first file of a mapped format, through the same runner, trust gate and loader as
/// `slopvac review`, and shuts down when the last engine of the run drops it.
pub(crate) struct PluginHost {
    id: String,
    config: Option<Arc<LoadedConfig>>,
    /// The run's `--offline` flag, which the environment and the config can only turn on.
    offline: bool,
    state: Mutex<State>,
}

impl PluginHost {
    const fn new(id: String, config: Option<Arc<LoadedConfig>>, offline: bool) -> Self {
        Self {
            id,
            config,
            offline,
            state: Mutex::new(State::Idle),
        }
    }

    /// The project root of the run, where the runner reads the lock and the config.
    fn root(&self) -> PathBuf {
        self.config
            .as_ref()
            .map_or_else(PathBuf::new, |c| c.root.clone())
    }

    /// Start the plugin, or the code of the refusal. The runner starts offline, so it
    /// fetches nothing. In offline mode a plugin that declares network use does not start.
    fn start(&self) -> Result<Plugin, &'static str> {
        let root = self.root();
        let env = crate::env::SystemEnv;
        let offline = crate::offline::project(self.offline, &env, self.config.as_deref());
        crate::run::with_plugin_runner(
            true,
            &env,
            &root,
            self.config.as_deref(),
            |runner, loader| {
                let started = runner
                    .locked_code(&self.id)
                    .and_then(|locked| runner.require_trust_env().map(|()| locked))
                    .map_err(|e| e.code())
                    .and_then(|locked| loader.try_load(&locked).map_err(|e| e.code()))
                    .and_then(|(plugin, spec)| {
                        runner
                            .start(&plugin, spec, &host_config(offline))
                            .map_err(|e| e.code())
                    });
                Ok(started)
            },
        )
        .unwrap_or_else(|e: CliError| Err(e.code))
    }

    /// Read one file of `format` through the hook `hook`, starting the plugin first when no
    /// file reached it yet.
    fn extract(
        &self,
        hook: &str,
        format: BinaryFormat,
        bytes: &[u8],
    ) -> Result<Reply, HookFailure> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if matches!(*state, State::Idle) {
            *state = match self.start() {
                Ok(plugin) => State::Started(Box::new(plugin)),
                Err(code) => State::Failed(code),
            };
        }
        match &*state {
            State::Started(plugin) => plugin
                .binary_extract(hook, format, bytes, None)
                .map_err(|e| HookFailure::new(e.slopvac_code())),
            State::Failed(code) => Err(HookFailure::new(code)),
            State::Idle => Err(HookFailure::new("plugin-not-loaded")),
        }
    }
}

impl Drop for PluginHost {
    /// The run is over: a started plugin gets `shutdown` and `exit`. The run's result is
    /// already final, so the outcome of the shutdown changes nothing.
    fn drop(&mut self) {
        let state = std::mem::replace(
            self.state.get_mut().unwrap_or_else(PoisonError::into_inner),
            State::Idle,
        );
        if let State::Started(plugin) = state {
            drop((*plugin).shutdown());
        }
    }
}

/// The host settings for a binary extractor: its standard error reaches the debug log by
/// length only, because the plugin receives the whole file and can echo it (threat model C1).
/// `offline` is the run's resolved offline mode.
fn host_config(offline: bool) -> HostConfig {
    HostConfig {
        stderr_log: StderrLog::Lengths,
        offline,
        ..HostConfig::default()
    }
}

/// One mapped format of a [`PluginHost`], as the engine's extractor for that format.
struct PluginHook {
    host: Arc<PluginHost>,
    hook: String,
    formats: [BinaryFormat; 1],
}

impl BinaryExtractor for PluginHook {
    fn formats(&self) -> &[BinaryFormat] {
        &self.formats
    }

    /// The engine calls [`BinaryExtractor::try_extract`]. A host failure here leaves the file
    /// unread.
    fn extract(&self, format: BinaryFormat, bytes: &[u8]) -> Reply {
        self.host
            .extract(&self.hook, format, bytes)
            .unwrap_or(Reply::Failed(Failure::Malformed))
    }

    fn source(&self) -> Extractor {
        Extractor::Plugin
    }

    /// The plugin host times the request itself, so the in-process `deadline` is unused.
    fn try_extract(
        &self,
        format: BinaryFormat,
        bytes: &[u8],
        deadline: Deadline,
    ) -> Result<Reply, HookFailure> {
        let _ = deadline;
        self.host.extract(&self.hook, format, bytes)
    }
}
