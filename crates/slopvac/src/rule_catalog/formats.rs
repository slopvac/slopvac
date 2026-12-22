//! The `[formats]` table of a run: which hook reads a binary format that two or more enabled
//! hooks claim (config.md, section 1.3.3; plugin-protocol.md, section 5.5.1, check H43).
//!
//! The run resolves each format once, from the manifests the load read, so no plugin starts
//! to decide a route. A format the config maps goes to the mapped hook only. A format two or
//! more hooks claim without a mapping goes to no extractor, and its files get
//! `binary-format-ambiguous`. A format mapped to a plugin hook reaches that hook through the
//! plugin's [`PluginHost`], which the run checks before it lints anything and which starts the
//! trusted plugin when the run lints the first file of a mapped format.
//!
//! The same table carries the run's `[hooks]` routes (config.md, section 1.3.4), so one host per
//! plugin serves every kind the run routes to it, and every routed plugin is checked before the
//! run lints its first document.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use slopvac_config::LoadedConfig;
use slopvac_engine::{BinaryExtractor, CodeScorer, CodeTagger, Engine, EngineError, HookFailure};
use slopvac_extract::{BinaryFormat, Deadline, Extractor, Failure, Family, Reply};
use slopvac_plugin_loader::{BINARY_EXTRACTOR_KIND, Packs};

use super::Purpose;
use super::messages::{ClaimantLabel, RuleCatalogError};
use crate::errors::CliError;
use crate::plugin_hooks::{PluginScorer, PluginTagger};
use crate::plugin_host::{self, PluginHost, Route, RouteKind};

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

/// The `[formats]` table and the `[hooks]` routes of a run's root config, with the config
/// itself when a route can need a plugin start.
#[derive(Clone, Debug, Default)]
pub(crate) struct FormatMap {
    entries: Vec<Mapped>,
    hooks: Vec<Route>,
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
                let place = plugin_host::place_of(setting);
                Some(Mapped {
                    format,
                    plugin: plugin.to_owned(),
                    hook: hook.to_owned(),
                    place,
                })
            })
            .collect();
        let hooks = plugin_host::hook_routes(config);
        let config = (!entries.is_empty() || !hooks.is_empty()).then(|| Arc::new(config.clone()));
        Self {
            entries,
            hooks,
            config,
            offline: false,
        }
    }

    /// This table without its `[hooks]` routes, for the language server, which ignores
    /// `[hooks]` (config.md, section 1.3.4).
    #[must_use]
    pub(crate) fn without_hooks(mut self) -> Self {
        self.hooks.clear();
        self
    }

    /// Whether the config names any `[hooks]` route.
    pub(crate) const fn has_hooks(&self) -> bool {
        !self.hooks.is_empty()
    }

    /// Every route of the run: each `[formats]` mapping to a plugin hook, then the `[hooks]`
    /// routes.
    pub(crate) fn routes(&self) -> Vec<Route> {
        let formats = self
            .entries
            .iter()
            .filter(|m| m.plugin != BUILT_IN)
            .map(|m| Route {
                kind: RouteKind::BinaryExtractor,
                plugin: m.plugin.clone(),
                hook: m.hook.clone(),
                claim: Some(m.format.as_str().to_owned()),
                min: None,
                key: format!("formats.{}", m.format.as_str()),
                place: m.place.clone(),
            });
        formats.chain(self.hooks.iter().cloned()).collect()
    }

    /// The root config of the run, when a route names a plugin.
    pub(crate) fn config(&self) -> Option<&LoadedConfig> {
        self.config.as_deref()
    }

    /// The run's `--offline` flag.
    pub(crate) const fn is_offline(&self) -> bool {
        self.offline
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
    taggers: Vec<Arc<dyn CodeTagger>>,
    scorers: Vec<Arc<dyn CodeScorer>>,
    extractors: Vec<ExtractorRoute>,
}

/// One key of `[hooks.extractors]`: the suffix, and the hook of its plugin's host that reads
/// the files that end with it.
#[derive(Clone)]
pub(crate) struct ExtractorRoute {
    /// The suffix, lower-case, as the config spells it.
    pub(crate) suffix: String,
    pub(crate) host: Arc<PluginHost>,
    /// The plugin-local hook id.
    pub(crate) hook: String,
    /// `<plugin>:<hook>`.
    pub(crate) label: String,
}

impl std::fmt::Debug for Routing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Routing")
            .field("ambiguous", &self.ambiguous)
            .field("plugins", &self.plugins.len())
            .field("taggers", &self.taggers.len())
            .field("scorers", &self.scorers.len())
            .field("extractors", &self.extractors.len())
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
    /// Every plugin that a route of the run reaches, `[hooks]` included, is checked before any
    /// document is linted and before anything is spawned: its manifest declares each routed hook
    /// as the route needs, offline mode allows its launch, and its trust hash is authorized
    /// (config.md, section 1.3.4). One host per plugin serves every route to it.
    ///
    /// A [`Purpose::Describe`] run calls no hook, so it keeps a `[hooks]` route of a kind that
    /// slopvac does not call yet: `lint --explain-config` shows the route that `lint` refuses.
    ///
    /// # Errors
    /// `config-format-unclaimed` for a mapping that names no hook that lists the format, a
    /// built-in one included; `config-hook-options-invalid`, `config-hook-unclaimed`, and the
    /// refusal of a routed plugin's preflight, such as `plugin-untrusted` or `plugin-revoked`;
    /// then, for a [`Purpose::Match`] run, `config-hook-unsupported` for a `[hooks]` route of a
    /// kind that slopvac does not call yet.
    pub(crate) fn new(
        packs: Option<&Packs>,
        map: &FormatMap,
        purpose: Purpose,
    ) -> Result<Self, CliError> {
        let claims = claims(packs);
        let mut routing = Self::default();
        if let Some(config) = map.config() {
            plugin_host::check_options(config, &map.hooks)?;
        }
        plugin_host::check_suffixes(&map.hooks)?;
        plugin_host::check_scorers(&map.hooks)?;
        plugin_host::check_claims(&map.hooks, packs)?;
        for mapped in &map.entries {
            let claimants = claims
                .get(mapped.format.as_str())
                .map(|(_, c)| c.iter().collect::<Vec<_>>())
                .unwrap_or_default();
            if !claimants.iter().any(|c| c.is(&mapped.plugin, &mapped.hook)) {
                return Err(unclaimed(mapped, &claimants));
            }
        }
        let hosts = hosts(map)?;
        if purpose == Purpose::Match {
            plugin_host::check_called(&map.hooks)?;
        }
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
            if matches!(target, Claimant::Plugin { .. })
                && let Some(host) = hosts.get(&mapped.plugin)
            {
                routing
                    .plugins
                    .push((mapped.format, Arc::clone(host), mapped.hook.clone()));
            }
        }
        for route in &map.hooks {
            let Some(host) = hosts.get(&route.plugin) else {
                continue;
            };
            match route.kind {
                RouteKind::Tagger => {
                    let declared = plugin_host::declared(packs, route)
                        .map(|d| d.tags.iter().cloned().collect())
                        .unwrap_or_default();
                    routing.taggers.push(Arc::new(PluginTagger {
                        host: Arc::clone(host),
                        hook: route.hook.clone(),
                        label: route.label(),
                        declared,
                    }));
                }
                RouteKind::Scorer => routing.scorers.push(Arc::new(PluginScorer {
                    host: Arc::clone(host),
                    hook: route.hook.clone(),
                    label: route.label(),
                    min: route.min,
                })),
                RouteKind::Extractor => {
                    if let Some(suffix) = &route.claim {
                        routing.extractors.push(ExtractorRoute {
                            suffix: suffix.clone(),
                            host: Arc::clone(host),
                            hook: route.hook.clone(),
                            label: route.label(),
                        });
                    }
                }
                _ => {}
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

    /// The mapped suffixes of `[hooks.extractors]`, which discovery selects.
    pub(crate) fn extractor_suffixes(&self) -> Vec<String> {
        self.extractors.iter().map(|r| r.suffix.clone()).collect()
    }

    /// The extractor route for a file named `name`: the longest mapped suffix that its
    /// ASCII-lowercased name ends with.
    pub(crate) fn extractor_for(&self, name: &str) -> Option<&ExtractorRoute> {
        let lower = name.to_ascii_lowercase();
        self.extractors
            .iter()
            .filter(|r| lower.ends_with(r.suffix.as_str()))
            .max_by_key(|r| r.suffix.len())
    }

    /// `engine` with these routes: each ambiguous format goes to no extractor, and each format
    /// mapped to a plugin hook goes to that hook.
    ///
    /// # Errors
    /// As [`Engine::with_resolved_binary_extractor`]; the routes list only hooks that list
    /// their format, so it refuses none of them.
    pub(crate) fn apply(&self, engine: Engine) -> Result<Engine, EngineError> {
        let engine = engine
            .with_code_taggers(self.taggers.clone())
            .with_code_scorers(self.scorers.clone());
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

/// One host for each plugin that a route of the run reaches through `lint`, after its
/// preflight: the routes of a plugin share its host, so it starts once per run at most. A plugin
/// whose routes `lint` never calls, such as a reporter, is checked when its command selects it.
///
/// # Errors
/// The first preflight refusal, in plugin order.
fn hosts(map: &FormatMap) -> Result<BTreeMap<String, Arc<PluginHost>>, CliError> {
    let mut routed: BTreeMap<String, Vec<(slopvac_plugins::HookKind, String)>> = BTreeMap::new();
    for route in map.routes().into_iter().filter(|r| r.kind.lint_calls()) {
        routed
            .entry(route.plugin.clone())
            .or_default()
            .push((route.kind.hook_kind(), route.hook.clone()));
    }
    let mut hosts = BTreeMap::new();
    for (plugin, hooks) in routed {
        plugin_host::preflight(&plugin, map.config(), map.is_offline())?;
        let host = PluginHost::for_plugin(plugin.clone(), hooks, map.config.clone(), map.offline);
        hosts.insert(plugin, Arc::new(host));
    }
    Ok(hosts)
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

/// The routes of a project config, as `slopvac doctor` reports them: each route with its status,
/// checked as a run checks it before it lints, and with no plugin started.
pub(crate) struct ConfigRoutes {
    config: Option<Arc<LoadedConfig>>,
    offline: bool,
}

impl ConfigRoutes {
    /// The routes of `config`, the resolved project config, for a run whose `--offline` flag is
    /// `offline`.
    pub(crate) const fn new(config: Option<Arc<LoadedConfig>>, offline: bool) -> Self {
        Self { config, offline }
    }
}

impl crate::doctor::RouteProbe for ConfigRoutes {
    fn routes(&self) -> Vec<crate::doctor::RouteLine> {
        let Some(config) = self.config.as_deref() else {
            return Vec::new();
        };
        FormatMap::of(Some(config))
            .routes()
            .iter()
            .map(|route| {
                let status = plugin_host::route_status(route, Some(config), self.offline);
                crate::doctor::RouteLine {
                    kind: route.kind.manifest_kind(),
                    hook: route.label(),
                    status: status.as_str(),
                    code: status.code(),
                }
            })
            .collect()
    }
}
